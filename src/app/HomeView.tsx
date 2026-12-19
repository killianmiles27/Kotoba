import React, {
  Suspense,
  lazy,
  useCallback,
  useMemo,
  useState,
  useRef,
  useEffect,
  useLayoutEffect,
} from "react";
import {
  Plus,
  Mic,
  ArrowUp,
  Square,
  ChevronDown,
  Folder,
  FileText,
  Presentation,
  Table2,
  Palette,
  PenTool,
  Paperclip,
  Globe,
  Check,
  Sparkles,
  Target,
  AtSign,
  Command,
  FileType2,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import {
  selectOtherLocalAiChat,
  useConversationStreamError,
  useIsConversationStreaming,
  useKotobaStore,
  useQueuedFollowUps,
} from "../lib/store";
import type { QueuedFollowUp } from "../lib/queuedFollowUps";
import {
  createFeedbackEntry,
  imageAttachmentLooksReady,
  isImageAttachmentFile,
  modelVisionExplicitlyUnsupported,
  processSingleAttachment,
  rejectedEntriesIfNoneAttachable,
  summarizeAttachmentFeedback,
  visionUnsupportedWarning,
  type AttachmentFeedbackEntry,
} from "../lib/attachmentFeedback";
import { resizeImageFileToLimit } from "../lib/imageResize";
import { getDeploymentProfile } from "../lib/harnessIpc";
import type { DeploymentProfile } from "../lib/harnessTypes";
import { useActiveTheme } from "../theme/useActiveTheme";
import { ComposerWren } from "../theme/ComposerWren";
import { ContextRing } from "../components/ContextRing";
import { ModelPickerPopover } from "../features/chat/ModelPickerPopover";
import { ArtifactPreviewCard } from "../features/home/ArtifactPreviewCard";
import { QuickAssistantPanel } from "../features/quick/QuickAssistantPanel";
import {
  applyCapturedTextToDraft,
  isEmptyPlaceholderConversation,
  isQuickModeSearch,
  normalizeQuickHandoff,
  prefillDraftForIntent,
  rankConversationsForHome,
  rankHomeIntents,
  type HomeIntent,
  type HomeIntentId,
  type QuickHandoffPayload,
} from "../lib/homeIntent";
// Chat (react-markdown / KaTeX / mermaid) and workspace views are lazy, so
// none of that graph loads on a Home cold start — only when a thread or a
// workspace section is actually shown.
const ChatThread = lazy(() =>
  import("../features/chat/ChatThread").then((m) => ({ default: m.ChatThread })),
);
const WorkspaceViews = lazy(() =>
  import("../features/workspace/WorkspaceViews").then((m) => ({
    default: m.WorkspaceViews,
  })),
);
// Heavy siblings of the composer, memoized so a draft keystroke (which only
// changes composer-local state) never re-renders them.
const MemoArtifactPreviewCard = React.memo(ArtifactPreviewCard);
const MemoModelPickerPopover = React.memo(ModelPickerPopover);

/** Optional subtle TPS badge beside the model picker — only rendered when user enables TPS in Settings. */
const ComposerTpsPill: React.FC = React.memo(() => {
  const showTps = useKotobaStore((s) => s.showTps);
  const liveTps = useKotobaStore((s) => s.liveTps);
  const lastTps = useKotobaStore((s) => s.lastTps);
  if (!showTps) return null;
  const val = liveTps ?? lastTps;
  return (
    <span
      data-testid="composer-tps-pill"
      title={liveTps !== null ? "Live generation speed" : "Last generation speed"}
      className="font-mono-code tabular-nums shrink-0 px-[6px] text-[10.5px] leading-[16px]"
      style={{ color: liveTps !== null ? "var(--presence-mint)" : "var(--muted)" }}
    >
      {val !== null ? `${val.toFixed(1)} tok/s` : "— tok/s"}
    </span>
  );
});
import { transcribeAudio } from "../lib/ipc";
import { getVisibleBounds } from "../lib/domBounds";
import {
  HOME_DRAFT_KEY,
  clearComposerDraft,
  readComposerDraft,
  transferComposerDraft,
  writeComposerDraft,
  type ComposerDraftSnapshot,
  type DraftStorageLike,
} from "../lib/composerDraft";
import { startDictation, type DictationHandle, type DictationResult } from "../lib/voice";
import type { Artifact, Message } from "../lib/types";
import type { SidebarSection } from "./Sidebar";
import { useMenuKeyboard } from "./useMenuKeyboard";

const EMPTY_MESSAGES: Message[] = [];

type MenuPlacement = "top" | "bottom";

interface SlashCommand {
  id: string;
  label: string;
  hint: string;
  template: string;
}

const SLASH_COMMANDS: SlashCommand[] = [
  { id: "plan", label: "/plan", hint: "Plan before executing", template: "" },
  { id: "research", label: "/research", hint: "Deep research synthesis", template: "" },
  { id: "doc", label: "/doc", hint: "Create a structured document", template: "Create a structured document: " },
  { id: "slides", label: "/slides", hint: "Create slides", template: "Create slides: " },
  { id: "sheet", label: "/sheet", hint: "Create a spreadsheet", template: "Create a spreadsheet: " },
  { id: "code", label: "/code", hint: "Write code", template: "Write code to: " },
  { id: "skill", label: "/skill", hint: "Apply a skill", template: "Apply a skill: " },
  { id: "compact", label: "/compact", hint: "Summarize concisely", template: "Summarize this conversation concisely: " },
];

type MentionKind = "project" | "skill" | "mcp";

interface MentionItem {
  key: string;
  kind: MentionKind;
  label: string;
  sublabel?: string;
}

function filterSlashCommands(query: string): SlashCommand[] {
  const q = query.trim().toLowerCase().replace(/^\//, "");
  if (!q) return SLASH_COMMANDS;
  return SLASH_COMMANDS.filter((c) => c.id.includes(q) || c.label.toLowerCase().includes(q));
}

interface ComposerTextareaProps {
  value: string;
  placeholder: string;
  minHeightClass: string;
  onChange: (e: React.ChangeEvent<HTMLTextAreaElement>) => void;
  onKeyDown: (e: React.KeyboardEvent<HTMLTextAreaElement>) => void;
  /** Ctrl+V of a screenshot or copied file attaches it instead of pasting text. */
  onPaste?: (e: React.ClipboardEvent<HTMLTextAreaElement>) => void;
}

/**
 * The composer textarea, isolated as its own component: typing re-renders
 * only this leaf (plus the small send/mascot affordances), never the page
 * backdrop, artifact folios, or model picker around it.
 */
const ComposerTextarea = React.memo(
  React.forwardRef<HTMLTextAreaElement, ComposerTextareaProps>(function ComposerTextarea(
    { value, placeholder, minHeightClass, onChange, onKeyDown, onPaste },
    ref,
  ) {
    return (
      <textarea
        ref={ref}
        id="composer-input"
        data-testid="composer-input"
        aria-label="Ask Kotoba anything"
        rows={1}
        value={value}
        onChange={onChange}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
        placeholder={placeholder}
        className={`w-full resize-none bg-transparent px-[16px] pt-[14px] pb-[8px] text-[15px] leading-[24px] focus:outline-none ${minHeightClass}`}
        style={{ color: "var(--ink)" }}
      />
    );
  }),
);

interface HomeViewProps {
  activeSection: SidebarSection;
  onSelectSection: (section: SidebarSection) => void;
  onOpenProviders: () => void;
  compact?: boolean;
  /** Deployment profile; resolved from the backend when the shell omits it. */
  deploymentProfile?: DeploymentProfile;
}

export const HomeView: React.FC<HomeViewProps> = ({
  activeSection,
  onSelectSection,
  onOpenProviders,
  compact = false,
  deploymentProfile,
}) => {
  const {
    error,
    projects,
    artifacts,
    activeConversationId,
    newConversation,
    loadMessages,
    sendMessage,
    cancelStream,
    enqueueFollowUp,
    removeQueuedFollowUp,
    stopAndSendFollowUp,
    retryQueuedFollowUp,
    openArtifact,
    createNewArtifact,
    openBrowserPane,
    attachmentsByConversation,
    attachFile,
    removeAttachment,
    loadAttachments,
    skills,
    mcpServers,
    refreshSkills,
    models,
    openPdfFile,
    conversations,
    providers,
    selectedModelId,
    setActiveConversation,
    setSelectedModel,
  } = useKotobaStore(
    useShallow((s) => ({
      error: s.error,
      projects: s.projects,
      artifacts: s.artifacts,
      activeConversationId: s.activeConversationId,
      newConversation: s.newConversation,
      loadMessages: s.loadMessages,
      sendMessage: s.sendMessage,
      cancelStream: s.cancelStream,
      enqueueFollowUp: s.enqueueFollowUp,
      removeQueuedFollowUp: s.removeQueuedFollowUp,
      stopAndSendFollowUp: s.stopAndSendFollowUp,
      retryQueuedFollowUp: s.retryQueuedFollowUp,
      openArtifact: s.openArtifact,
      createNewArtifact: s.createNewArtifact,
      openBrowserPane: s.openBrowserPane,
      attachmentsByConversation: s.attachmentsByConversation,
      attachFile: s.attachFile,
      removeAttachment: s.removeAttachment,
      loadAttachments: s.loadAttachments,
      skills: s.skills,
      mcpServers: s.mcpServers,
      refreshSkills: s.refreshSkills,
      models: s.models,
      openPdfFile: s.openPdfFile,
      conversations: s.conversations,
      providers: s.providers,
      selectedModelId: s.selectedModelId,
      setActiveConversation: s.setActiveConversation,
      setSelectedModel: s.setSelectedModel,
    })),
  );

  // ---------------------------------------------------------------------
  // Streaming selectors — deliberately NARROW *and primitive*.
  //
  // Streamed text committed to the store replaces the turn object ~30x per
  // second. Subscribing to that object here (as this component used to) made
  // the whole page — greeting, launcher strip, artifact folios, composer,
  // menus — reconcile on every commit of every answer. Home only needs two
  // cheap questions: "is this chat busy?" and "did the turn fail?". Both are
  // primitives that change at most twice per turn; the live text itself is
  // rendered by the chat thread's own leaf subscription.
  // ---------------------------------------------------------------------
  const isStreaming = useIsConversationStreaming(activeConversationId);
  const activeStreamError = useConversationStreamError(activeConversationId);
  const queuedFollowUps = useQueuedFollowUps(activeConversationId);
  const otherLocalAiStreamingIds = useKotobaStore(
    useShallow((s) =>
      Object.keys(s.streamingByConversation).filter(
        (id) => id !== s.activeConversationId && s.streamingByConversation[id]?.isStreaming,
      ),
    ),
  );

  // Built-in Local AI answers one chat at a time. When a *different*
  // conversation is mid-answer on Local AI, the composer must not fire a
  // second turn that can only be rejected by the backend.
  const activeOtherLocalChat = useMemo(
    () =>
      selectOtherLocalAiChat({
        activeConversationId,
        // Only the ids that are actually streaming: the selector reads nothing
        // else from this map, so the 60fps text churn never reaches it.
        streamingByConversation: Object.fromEntries(
          otherLocalAiStreamingIds.map((id) => [
            id,
            { text: "", thinking: "", toolCalls: [], isStreaming: true, error: null },
          ]),
        ),
        conversations,
        models,
        providers,
        selectedModelId,
      }),
    [
      activeConversationId,
      otherLocalAiStreamingIds,
      conversations,
      models,
      providers,
      selectedModelId,
    ],
  );
  const activeMessages = useKotobaStore((s) =>
    s.activeConversationId ? (s.messagesByConversation[s.activeConversationId] ?? EMPTY_MESSAGES) : EMPTY_MESSAGES,
  );

  const [draft, setDraft] = useState("");
  const [deepResearch, setDeepResearch] = useState(false);
  const [planMode, setPlanMode] = useState(false);
  const [slashIndex, setSlashIndex] = useState(0);
  const [mentionIndex, setMentionIndex] = useState(0);
  const [popDismissed, setPopDismissed] = useState(false);
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);
  // Per-file attachment feedback (A04): one entry per picked/dropped/pasted
  // file, updated in place as each file is validated/attached so a bad file
  // never aborts the rest of a mixed batch.
  const [fileFeedback, setFileFeedback] = useState<AttachmentFeedbackEntry[]>([]);
  const feedbackFilesRef = useRef<Map<string, File>>(new Map());
  const feedbackConvRef = useRef<Map<string, string>>(new Map());
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [dictating, setDictating] = useState(false);
  // True from the click until `startDictation` resolves or rejects. The mic
  // button is disabled on it and the toggle is guarded by a ref, because
  // `dictating` only flips after getUserMedia resolves.
  const [dictationStarting, setDictationStarting] = useState(false);
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [dictationError, setDictationError] = useState<string | null>(null);
  // Send is optimistic (chips + draft clear instantly) but never silent: a
  // failed IPC restores both and explains itself here.
  const [submitError, setSubmitError] = useState<string | null>(null);
  // Double-submit guard: a fast Enter/click pair must not open two turns.
  const submittingRef = useRef(false);
  // Home greeting is only shown once we know the chat is really empty, and
  // never when the transcript failed to load (that used to render as "new
  // chat" and let the user send into a thread with an invisible history).
  const [messagesLoading, setMessagesLoading] = useState(false);
  const [messagesError, setMessagesError] = useState<string | null>(null);
  const [attachmentsError, setAttachmentsError] = useState<string | null>(null);
  // Bumped by the failure card's Retry button to re-run the load effect.
  const [messagesReloadToken, setMessagesReloadToken] = useState(0);
  // Calm inline notice used when this deployment is air-gapped.
  const [airgapNotice, setAirgapNotice] = useState<string | null>(null);
  // B02/B03 quick assistant: open immediately for ?mode=quick, otherwise
  // toggled from Home. B04: the intent chip the user last picked.
  const [quickOpen, setQuickOpen] = useState<boolean>(() => {
    try {
      return isQuickModeSearch(window.location.search);
    } catch {
      return false;
    }
  });
  const [selectedIntentId, setSelectedIntentId] = useState<HomeIntentId | null>(null);
  const [quickFileNotice, setQuickFileNotice] = useState<string | null>(null);

  // Crash-safe composer draft persistence, keyed per conversation ('home' fallback).
  const draftKey = activeConversationId ?? HOME_DRAFT_KEY;
  const prevDraftKeyRef = useRef(draftKey);
  const draftTimerRef = useRef<number | null>(null);
  const pendingDraftRef = useRef<{ key: string; snapshot: ComposerDraftSnapshot } | null>(null);
  const pendingHomeTransferRef = useRef<ComposerDraftSnapshot | null>(null);
  const transferredToKeyRef = useRef<string | null>(null);
  const lastLoadedDraftRef = useRef<{
    key: string;
    text: string;
    selectedProjectId: string | null;
    deepResearch: boolean;
    planMode: boolean;
  } | null>(null);
  const hydratedDraftKeyRef = useRef<string | null>(null);
  const lastAutoSizeRef = useRef<{ lines: number; wrapBucket: number }>({
    lines: 1,
    wrapBucket: 0,
  });
  const impactTimerRef = useRef<number | null>(null);
  const [resolvedProfile, setResolvedProfile] = useState<DeploymentProfile | null>(
    deploymentProfile ?? null,
  );

  // Air-gapped deployments have no live browser: launching one would strand the
  // user on a duckduckgo.com error page. The shell passes the profile when it
  // has it; otherwise read it once from the backend (Standard on failure).
  useEffect(() => {
    if (deploymentProfile) {
      setResolvedProfile(deploymentProfile);
      return;
    }
    let cancelled = false;
    void getDeploymentProfile()
      .then((view) => {
        if (!cancelled) setResolvedProfile(view.profile);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [deploymentProfile]);
  const airgapped = resolvedProfile === "defense_airgap";

  // One-shot "impact frame" on the composer for decisive actions (send).
  const triggerImpact = useCallback(() => {
    const el = composerRef.current;
    if (!el) return;
    el.classList.remove("kt-impact");
    // Force a reflow so a rapid second send restarts the animation.
    void el.offsetWidth;
    el.classList.add("kt-impact");
    if (impactTimerRef.current !== null) window.clearTimeout(impactTimerRef.current);
    impactTimerRef.current = window.setTimeout(() => {
      el.classList.remove("kt-impact");
      impactTimerRef.current = null;
    }, 220);
  }, []);

  const getDraftStorage = useCallback((): DraftStorageLike | null => {
    try {
      return window.localStorage;
    } catch {
      return null;
    }
  }, []);

  // Debounced draft persistence: write at most once per 300ms pause, and
  // flush the pending value on submit / conversation switch / unmount.
  const flushDraft = useCallback(() => {
    if (draftTimerRef.current !== null) {
      window.clearTimeout(draftTimerRef.current);
      draftTimerRef.current = null;
    }
    const pending = pendingDraftRef.current;
    if (!pending) return;
    pendingDraftRef.current = null;
    writeComposerDraft(getDraftStorage(), pending.key, pending.snapshot);
  }, [getDraftStorage]);
  const scheduleDraftSave = useCallback(
    (key: string, snapshot: ComposerDraftSnapshot) => {
      pendingDraftRef.current = { key, snapshot };
      if (draftTimerRef.current !== null) window.clearTimeout(draftTimerRef.current);
      draftTimerRef.current = window.setTimeout(() => {
        draftTimerRef.current = null;
        flushDraft();
      }, 300);
    },
    [flushDraft],
  );
  const cancelPendingDraft = useCallback(() => {
    if (draftTimerRef.current !== null) {
      window.clearTimeout(draftTimerRef.current);
      draftTimerRef.current = null;
    }
    pendingDraftRef.current = null;
  }, []);

  // Auto-resize is a layout read (scrollHeight); only pay for it when the
  // line count changes or the text crosses a ~wrap-length bucket, never
  // on every character.
  const resizeTextareaIfNeeded = useCallback(
    (el: HTMLTextAreaElement | null, value: string, force = false) => {
      if (!el) return;
      const lines = value ? value.split("\n").length : 1;
      const wrapBucket = Math.floor(value.length / 72);
      const last = lastAutoSizeRef.current;
      if (!force && lines === last.lines && wrapBucket === last.wrapBucket) return;
      lastAutoSizeRef.current = { lines, wrapBucket };
      el.style.height = "auto";
      el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
    },
    [],
  );
  const dictationRef = useRef<DictationHandle | null>(null);
  const dictationBaseRef = useRef("");
  // Synchronous in-flight sentinels: two mic clicks in the same tick must not
  // both pass the `dictating` check, or the second handle overwrites the first
  // and the mic stays live forever. `dictationAbortRef` carries a stop request
  // that arrived while getUserMedia was still resolving.
  const dictationStartingRef = useRef(false);
  const dictationAbortRef = useRef(false);
  const lastLevelRef = useRef(0);
  const dictationErrorTimerRef = useRef<number | null>(null);
  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [projectMenuOpen, setProjectMenuOpen] = useState(false);
  // Shown when someone with no enabled model hits Send. The draft is kept and
  // the provider flow opens, instead of a conversation that can only error.
  const [noProviderNotice, setNoProviderNotice] = useState(false);
  // Set for a beat when Send is pressed while Local AI is busy elsewhere, so
  // the banner the user should read is the thing that visibly reacts.
  const [localBusyNudged, setLocalBusyNudged] = useState(false);
  const localBusyNudgeTimer = useRef<number | null>(null);
  const nudgeLocalBusyBanner = useCallback(() => {
    setLocalBusyNudged(true);
    if (localBusyNudgeTimer.current !== null) {
      window.clearTimeout(localBusyNudgeTimer.current);
    }
    localBusyNudgeTimer.current = window.setTimeout(() => {
      localBusyNudgeTimer.current = null;
      setLocalBusyNudged(false);
    }, 1600);
  }, []);
  const [plusMenuPlacement, setPlusMenuPlacement] = useState<MenuPlacement>("top");
  const [projectMenuPlacement, setProjectMenuPlacement] = useState<MenuPlacement>("top");
  const [plusMenuMaxHeight, setPlusMenuMaxHeight] = useState<number | null>(null);
  const [projectMenuMaxHeight, setProjectMenuMaxHeight] = useState<number | null>(null);
  const [plusMenuLeft, setPlusMenuLeft] = useState<number | null>(null);
  const [projectMenuLeft, setProjectMenuLeft] = useState<number | null>(null);
  const [composerWidth, setComposerWidth] = useState(720);
  // 30s per-conversation freshness cache: clicking between recent chats
  // must not re-run loadMessages/loadAttachments IPC round-trips.
  const lastFetchedAtRef = useRef<Record<string, number>>({});

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const composerRef = useRef<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const plusMenuRef = useRef<HTMLDivElement | null>(null);
  const projectMenuRef = useRef<HTMLDivElement | null>(null);
  const plusTriggerRef = useRef<HTMLButtonElement | null>(null);
  const projectTriggerRef = useRef<HTMLButtonElement | null>(null);
  const plusPlacementDecidedRef = useRef(false);
  const projectPlacementDecidedRef = useRef(false);
  const plusMenuNaturalHeightRef = useRef(0);
  const projectMenuNaturalHeightRef = useRef(0);

  const PLUS_MENU_ID = "plus-create-menu";
  const PROJECT_MENU_ID = "project-menu";
  // Menus are mutually exclusive (opening one closes the other), preserving
  // the previous toggle behaviour; dismissal/focus rules live in the hook.
  const plusMenu = useMenuKeyboard({
    open: plusMenuOpen,
    containerRef: plusMenuRef,
    triggerRef: plusTriggerRef,
    onRequestOpen: () => {
      setPlusMenuOpen(true);
      setProjectMenuOpen(false);
    },
    onRequestClose: () => setPlusMenuOpen(false),
  });
  const projectMenu = useMenuKeyboard({
    open: projectMenuOpen,
    containerRef: projectMenuRef,
    triggerRef: projectTriggerRef,
    onRequestOpen: () => {
      setProjectMenuOpen(true);
      setPlusMenuOpen(false);
    },
    onRequestClose: () => setProjectMenuOpen(false),
  });
  // B04: the Home studio launcher strip (and its More menu) is gone —
  // studios stay reachable from the binder rail and the composer + menu.

  const showComposerWren = useKotobaStore((s) => s.showComposerWren);
  const wrenWatchingAgent = useKotobaStore((s) => s.showComposerWren && s.agentActivity.active);
  const otherLocalChatId = activeOtherLocalChat?.id ?? null;

  // The nudge is only meaningful while another Local AI chat holds the turn.
  useEffect(() => {
    if (otherLocalChatId === null) setLocalBusyNudged(false);
  }, [otherLocalChatId]);
  useEffect(
    () => () => {
      if (localBusyNudgeTimer.current !== null) {
        window.clearTimeout(localBusyNudgeTimer.current);
      }
    },
    [],
  );
  // Home must not start a conversation when no enabled model can answer it.
  const hasUsableModel = models.some((m) => m.enabled);
  // A03: mirror the backend vision gate — warn inline, before/at attach time,
  // when the selected model explicitly lacks the `vision` capability.
  // Empty/unknown capabilities are treated as unknown (vision-capable),
  // exactly like `model_vision_explicitly_unsupported` in the backend.
  const selectedModel = models.find((m) => m.id === selectedModelId) ?? null;
  const visionUnsupported = modelVisionExplicitlyUnsupported(selectedModel?.capabilities);
  const showThread =
    activeMessages.length > 0 || isStreaming || Boolean(activeStreamError);
  const recentArtifacts: Artifact[] = useMemo(() => artifacts.slice(0, 3), [artifacts]);
  const showArtifactsRow = !compact && recentArtifacts.length > 0;

  const captureCurrentDraftSnapshot = useCallback((): ComposerDraftSnapshot => {
    const el = textareaRef.current;
    return {
      text: draft,
      selectionStart: el ? el.selectionStart : null,
      selectionEnd: el ? el.selectionEnd : null,
      selectedProjectId,
      deepResearch,
      planMode,
    };
  }, [draft, selectedProjectId, deepResearch, planMode]);

  const commitPendingHomeTransfer = useCallback(
    (targetConversationId: string): ComposerDraftSnapshot | null => {
      const pending = pendingHomeTransferRef.current;
      if (!pending || !targetConversationId || targetConversationId === HOME_DRAFT_KEY) {
        return null;
      }
      pendingHomeTransferRef.current = null;
      cancelPendingDraft();
      const result = transferComposerDraft(
        getDraftStorage(),
        HOME_DRAFT_KEY,
        targetConversationId,
        pending,
        { preserveExistingTarget: true },
      );
      transferredToKeyRef.current = targetConversationId;
      return result.snapshot;
    },
    [cancelPendingDraft, getDraftStorage],
  );

  // Load the persisted draft whenever the active conversation changes.
  // When attaching/dropping/pasting a file from Home creates a new
  // conversation, transfer the pending Home draft atomically instead of
  // letting this effect wipe the composer with an empty slot.
  useEffect(() => {
    let snapshot: ComposerDraftSnapshot;
    const isHomeToNewConvTransfer =
      pendingHomeTransferRef.current !== null &&
      prevDraftKeyRef.current === HOME_DRAFT_KEY &&
      draftKey !== HOME_DRAFT_KEY;

    if (isHomeToNewConvTransfer) {
      snapshot = commitPendingHomeTransfer(draftKey) ?? readComposerDraft(getDraftStorage(), draftKey);
    } else if (transferredToKeyRef.current === draftKey) {
      transferredToKeyRef.current = null;
      snapshot = readComposerDraft(getDraftStorage(), draftKey);
    } else {
      snapshot = readComposerDraft(getDraftStorage(), draftKey);
    }

    lastLoadedDraftRef.current = {
      key: draftKey,
      text: snapshot.text,
      selectedProjectId: snapshot.selectedProjectId,
      deepResearch: snapshot.deepResearch,
      planMode: snapshot.planMode,
    };
    hydratedDraftKeyRef.current = draftKey;
    setDraft(snapshot.text);
    setSelectedProjectId(snapshot.selectedProjectId);
    setDeepResearch(snapshot.deepResearch);
    setPlanMode(snapshot.planMode);

    if (
      snapshot.text.length > 0 &&
      (snapshot.selectionStart !== null || snapshot.selectionEnd !== null)
    ) {
      window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        const start = snapshot.selectionStart ?? snapshot.text.length;
        const end = snapshot.selectionEnd ?? start;
        try {
          el.setSelectionRange(start, end);
        } catch {
          // Non-selectable input state — ignore.
        }
        resizeTextareaIfNeeded(el, snapshot.text, true);
      });
    }
  }, [draftKey, commitPendingHomeTransfer, getDraftStorage, resizeTextareaIfNeeded]);

  // Onboarding starter hand-off: a starter prompt arrives either as a window
  // event (modal still mounted) or through sessionStorage (modal unmounted
  // before Home re-rendered). Either way the text lands in the composer with
  // the caret on `[topic]` so the user only fills the blank.
  useEffect(() => {
    const applyPrefill = (text: string) => {
      if (!text) return;
      setDraft(text);
      setPopDismissed(false);
      setSlashIndex(0);
      setMentionIndex(0);
      window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        const topicAt = text.indexOf("[topic]");
        if (topicAt >= 0) {
          el.setSelectionRange(topicAt, topicAt + "[topic]".length);
        } else {
          el.setSelectionRange(text.length, text.length);
        }
        resizeTextareaIfNeeded(el, text, true);
      });
    };
    const onPrefill = (event: Event) => {
      const detail = (event as CustomEvent<unknown>).detail;
      if (typeof detail === "string") {
        applyPrefill(detail);
        return;
      }
      if (detail && typeof detail === "object") {
        const record = detail as Record<string, unknown>;
        const text = record.text ?? record.prompt ?? record.template;
        if (typeof text === "string") applyPrefill(text);
      }
    };
    window.addEventListener("kotoba:prefill-composer", onPrefill);
    try {
      const pending = window.sessionStorage.getItem("kotoba:pending-starter");
      if (pending) {
        window.sessionStorage.removeItem("kotoba:pending-starter");
        applyPrefill(pending);
      }
    } catch {
      // Storage unavailable (private mode) — the event path still works.
    }
    return () => window.removeEventListener("kotoba:prefill-composer", onPrefill);
  }, [resizeTextareaIfNeeded]);

  // A connected model makes the "Connect an AI" notice obsolete.
  useEffect(() => {
    if (hasUsableModel) setNoProviderNotice(false);
  }, [hasUsableModel]);

  // Persist the draft debounced (300ms). Switching conversations first
  // flushes any pending draft into the *old* slot, so a stale draft is
  // never written into the newly selected conversation's slot.
  useEffect(() => {
    if (prevDraftKeyRef.current !== draftKey) {
      if (transferredToKeyRef.current === draftKey) {
        transferredToKeyRef.current = null;
      } else {
        flushDraft();
      }
      prevDraftKeyRef.current = draftKey;
      return;
    }
    if (hydratedDraftKeyRef.current !== draftKey) return;
    const loaded = lastLoadedDraftRef.current;
    if (
      loaded &&
      loaded.key === draftKey &&
      loaded.text === draft &&
      loaded.selectedProjectId === selectedProjectId &&
      loaded.deepResearch === deepResearch &&
      loaded.planMode === planMode
    ) {
      return;
    }
    lastLoadedDraftRef.current = null;
    const el = textareaRef.current;
    scheduleDraftSave(draftKey, {
      text: draft,
      selectionStart: el ? el.selectionStart : null,
      selectionEnd: el ? el.selectionEnd : null,
      selectedProjectId,
      deepResearch,
      planMode,
    });
  }, [draft, selectedProjectId, deepResearch, planMode, draftKey, flushDraft, scheduleDraftSave]);

  // Flush any debounced draft when the composer unmounts.
  useEffect(() => () => flushDraft(), [flushDraft]);

  // Keep the textarea auto-sized when dictation streams text into it
  // (gated: only when line count / wrap bucket actually changes).
  useEffect(() => {
    resizeTextareaIfNeeded(textareaRef.current, draft);
  }, [draft, resizeTextareaIfNeeded]);

  // Release the microphone / AudioContext on unmount.
  useEffect(() => {
    return () => {
      if (dictationErrorTimerRef.current !== null) {
        window.clearTimeout(dictationErrorTimerRef.current);
      }
      if (impactTimerRef.current !== null) {
        window.clearTimeout(impactTimerRef.current);
        impactTimerRef.current = null;
      }
      const handle = dictationRef.current;
      dictationRef.current = null;
      // An in-flight `startDictation` must release the handle it is about to
      // get: it would otherwise resolve after unmount with nobody to stop it.
      dictationAbortRef.current = true;
      if (handle) void handle.stop().catch(() => {});
    };
  }, []);

  useEffect(() => {
    const el = composerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    // rAF-throttled: at most one setComposerWidth render per frame, never
    // one per pixel while dragging a resize handle.
    let raf = 0;
    const update = () => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        setComposerWidth(el.clientWidth);
      });
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => {
      if (raf) cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, [showThread, activeSection]);

  const hasCachedMessages = useKotobaStore((s) =>
    activeConversationId ? s.messagesByConversation[activeConversationId] !== undefined : false,
  );
  useEffect(() => {
    if (!activeConversationId) {
      setMessagesError(null);
      setAttachmentsError(null);
      return;
    }
    // Freshness cache: if messagesByConversation[activeConversationId]
    // already exists and was fetched <30s ago (and is not currently
    // streaming), skip redundant IPC round-trips entirely.
    const cachedMessages =
      useKotobaStore.getState().messagesByConversation[activeConversationId];
    const lastFetchedAt = lastFetchedAtRef.current[activeConversationId];
    const isFresh =
      cachedMessages !== undefined &&
      lastFetchedAt !== undefined &&
      Date.now() - lastFetchedAt < 30000;
    const currentlyStreaming = Boolean(
      useKotobaStore.getState().streamingByConversation[activeConversationId]
        ?.isStreaming,
    );
    if (isFresh && !currentlyStreaming) {
      setMessagesLoading(false);
      setMessagesError(null);
      setAttachmentsError(null);
      return;
    }
    // Opening a chat whose transcript has not arrived yet must show a calm
    // skeleton, not the Home greeting (which reads as "nothing here").
    let cancelled = false;
    setMessagesLoading(true);
    setMessagesError(null);
    setAttachmentsError(null);
    void loadMessages(activeConversationId)
      .then(() => {
        if (cancelled) return;
        // Freshness is stamped only after a successful read: a failed load
        // must not look "fresh" for the next 30s.
        lastFetchedAtRef.current[activeConversationId] = Date.now();
        setMessagesError(null);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        delete lastFetchedAtRef.current[activeConversationId];
        setMessagesError(
          err instanceof Error && err.message.trim()
            ? err.message.trim()
            : "Could not load this conversation.",
        );
      })
      .finally(() => {
        if (!cancelled) setMessagesLoading(false);
      });
    void loadAttachments(activeConversationId)
      .then(() => {
        if (!cancelled) setAttachmentsError(null);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setAttachmentsError(
          err instanceof Error && err.message.trim()
            ? err.message.trim()
            : "Could not load this conversation's attachments.",
        );
      });
    return () => {
      cancelled = true;
    };
  }, [activeConversationId, hasCachedMessages, loadMessages, loadAttachments, messagesReloadToken]);

  const retryLoadMessages = useCallback(() => {
    if (!activeConversationId) return;
    delete lastFetchedAtRef.current[activeConversationId];
    setMessagesError(null);
    setAttachmentsError(null);
    setMessagesReloadToken((t) => t + 1);
  }, [activeConversationId]);

  // Composer chips are only unsent attachments: rows already pinned to a
  // sent message (`message_id` set) belong to the transcript, never here.
  const currentAttachments = activeConversationId
    ? (attachmentsByConversation[activeConversationId] ?? []).filter((att) => !att.message_id)
    : [];

  // A03: images sent on earlier turns stay addressable by filename. There is
  // no attachment-picker in SendMessageInput yet (see evidence report), so
  // the composer references them by name and the backend re-sends the
  // conversation history they belong to.
  const earlierImageAttachments = activeConversationId
    ? (attachmentsByConversation[activeConversationId] ?? []).filter(
        (att) => Boolean(att.message_id) && att.mime_type.toLowerCase().startsWith("image/"),
      )
    : [];
  const showVisionWarning =
    visionUnsupported &&
    (currentAttachments.some((att) => att.mime_type.toLowerCase().startsWith("image/")) ||
      fileFeedback.some((e) => e.kind === "image" && e.state !== "skipped"));

  const patchFeedbackEntry = useCallback((next: AttachmentFeedbackEntry) => {
    setFileFeedback((prev) => prev.map((e) => (e.id === next.id ? next : e)));
  }, []);

  const formatByteSize = (bytes: number): string => {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  };

  const readFileAsBase64 = (file: File): Promise<string> =>
    new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => {
        const result = typeof reader.result === "string" ? reader.result : "";
        resolve(result.includes(",") ? result.slice(result.indexOf(",") + 1) : result);
      };
      reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
      reader.readAsDataURL(file);
    });

  const guessMimeType = (file: File): string => {
    if (file.type) return file.type;
    const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
    const known: Record<string, string> = {
      pdf: "application/pdf",
      docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      csv: "text/csv",
      md: "text/markdown",
      txt: "text/plain",
      json: "application/json",
      png: "image/png",
      jpg: "image/jpeg",
      jpeg: "image/jpeg",
      webp: "image/webp",
    };
    return known[ext] ?? "application/octet-stream";
  };

  const handleAttachFiles = async (files: FileList | File[] | null) => {
    const list = files ? Array.from(files) : [];
    if (list.length === 0) return;
    setAttachError(null);
    const entries = list.map((f) => createFeedbackEntry(f));
    setFileFeedback(entries);
    const rejected = rejectedEntriesIfNoneAttachable(entries);
    if (rejected) {
      rejected.forEach(patchFeedbackEntry);
      return;
    }
    try {
      // Stage the Home draft BEFORE creating a conversation (A01), so the
      // draft-load effect can never wipe the composer on the id flip.
      let convId = activeConversationId;
      if (!convId) {
        const snapshot = captureCurrentDraftSnapshot();
        cancelPendingDraft();
        pendingHomeTransferRef.current = snapshot;
        const rawName = list[0]?.name.replace(/\.[^.]+$/, "").trim() ?? "";
        // A pasted screenshot's generated filename would read as a chat title;
        // name the chat for what the user actually did instead.
        const isPaste = /^pasted-image-/i.test(rawName);
        const firstName = isPaste ? "" : rawName;
        let created;
        try {
          created = await newConversation({
            title: firstName ? firstName.slice(0, 42) : isPaste ? "Screenshot" : "New chat",
            project_id: snapshot.selectedProjectId,
          });
        } catch (createErr) {
          pendingHomeTransferRef.current = null;
          throw createErr;
        }
        convId = created.id;
        commitPendingHomeTransfer(convId);
      }
      feedbackFilesRef.current = new Map(entries.map((e, i) => [e.id, list[i]]));
      // One file at a time (A04): each file is pre-validated from metadata
      // before any base64 read, and a failure is recorded on that file's
      // entry only — the rest of a mixed batch still attaches.
      for (let i = 0; i < list.length; i++) {
        const file = list[i];
        feedbackConvRef.current.set(entries[i].id, convId);
        await processSingleAttachment(
          file,
          {
            visionUnsupported,
            visionModelName: selectedModel?.display_name ?? selectedModel?.model_id ?? null,
            onState: patchFeedbackEntry,
            attach: async (f) => {
              const one = f as File;
              const att = await attachFile(convId, one.name, guessMimeType(one), await readFileAsBase64(one));
              if (isImageAttachmentFile(one) && !imageAttachmentLooksReady(att)) {
                await removeAttachment(att.id, convId).catch(() => {});
                throw new Error(
                  `“${one.name}” was stored without a readable image payload, so it is not shown as ready. Resize it under 4 MiB and try again.`,
                );
              }
            },
          },
          entries[i].id,
        );
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : "Could not attach file.";
      setAttachError(message);
      setFileFeedback((prev) =>
        prev.map((e) =>
          e.state === "pending" ? { ...e, state: "failed" as const, code: "attach-failed" as const, message } : e,
        ),
      );
    }
  };

  // Retry ONLY the failed file (A04) — the originally picked File is kept in
  // feedbackFilesRef; every other entry in the batch is untouched.
  const retryFeedbackEntry = async (entryId: string) => {
    const file = feedbackFilesRef.current.get(entryId);
    const convId = feedbackConvRef.current.get(entryId) ?? activeConversationId;
    if (!file || !convId) return;
    await processSingleAttachment(
      file,
      {
        visionUnsupported,
        visionModelName: selectedModel?.display_name ?? selectedModel?.model_id ?? null,
        onState: patchFeedbackEntry,
        attach: async (f) => {
          const one = f as File;
          const att = await attachFile(convId, one.name, guessMimeType(one), await readFileAsBase64(one));
          if (isImageAttachmentFile(one) && !imageAttachmentLooksReady(att)) {
            await removeAttachment(att.id, convId).catch(() => {});
            throw new Error(
              `“${one.name}” was stored without a readable image payload, so it is not shown as ready. Resize it under 4 MiB and try again.`,
            );
          }
        },
      },
      entryId,
    );
  };

  // A03: shrink an oversized image locally on canvas, then attach the
  // resized copy. The raw error stays visible on any failure — the
  // original oversized image is never shown as ready.
  const resizeFeedbackEntry = async (entryId: string) => {
    const file = feedbackFilesRef.current.get(entryId);
    const convId = feedbackConvRef.current.get(entryId) ?? activeConversationId;
    const current = fileFeedback.find((e) => e.id === entryId);
    if (!file || !convId || !current) return;
    patchFeedbackEntry({ ...current, state: "pending", message: "Resizing locally…" });
    let resized: File;
    try {
      resized = await resizeImageFileToLimit(file);
    } catch (err) {
      patchFeedbackEntry({
        ...current,
        state: "failed",
        code: "image-too-large",
        action: "resize-image",
        message: err instanceof Error ? err.message : `Could not resize “${file.name}”.`,
      });
      return;
    }
    feedbackFilesRef.current.set(entryId, resized);
    await processSingleAttachment(
      resized,
      {
        visionUnsupported,
        visionModelName: selectedModel?.display_name ?? selectedModel?.model_id ?? null,
        onState: patchFeedbackEntry,
        attach: async (f) => {
          const one = f as File;
          await attachFile(convId, one.name, guessMimeType(one), await readFileAsBase64(one));
        },
      },
      entryId,
    );
  };

  const dismissFeedbackEntry = (entryId: string) => {
    feedbackFilesRef.current.delete(entryId);
    feedbackConvRef.current.delete(entryId);
    setFileFeedback((prev) => prev.filter((e) => e.id !== entryId));
  };

  const dismissAllFeedback = () => {
    feedbackFilesRef.current.clear();
    feedbackConvRef.current.clear();
    setFileFeedback([]);
  };

  const handleDragOver = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    if (e.dataTransfer?.types?.includes("Files")) setIsDraggingFiles(true);
  };

  const handleDragLeave = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    if (e.currentTarget === e.target) setIsDraggingFiles(false);
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDraggingFiles(false);
    const files = e.dataTransfer?.files ?? null;
    if (files && files.length > 0) void handleAttachFiles(files);
  };

  /**
   * Ctrl+V with a screenshot or a copied file attaches it, exactly like a drag
   * or the attach button. Plain text pastes are left to the textarea.
   */
  const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const data = e.clipboardData;
    if (!data) return;
    const pasted: File[] = [];
    for (const item of Array.from(data.items ?? [])) {
      if (item.kind !== "file") continue;
      const file = item.getAsFile();
      if (file) pasted.push(file);
    }
    if (pasted.length === 0 && data.files && data.files.length > 0) {
      pasted.push(...Array.from(data.files));
    }
    if (pasted.length === 0) return;
    e.preventDefault();
    // Clipboard blobs arrive as "image.png" (or nameless); give them a name
    // the attachment chip can show, and one that keeps repeated pastes apart.
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
    const named = pasted.map((file, i) => {
      const generic = !file.name || file.name === "blob" || /^image\.(png|jpe?g|webp|gif)$/i.test(file.name);
      if (!generic) return file;
      const ext = (file.type.split("/")[1] || "png").replace(/[^a-z0-9]/gi, "");
      const suffix = pasted.length > 1 ? `-${i + 1}` : "";
      return new File([file], `pasted-image-${stamp}${suffix}.${ext || "png"}`, {
        type: file.type || "image/png",
      });
    });
    void handleAttachFiles(named);
  };

  const showDictationError = (message: string) => {
    setDictationError(message);
    if (dictationErrorTimerRef.current !== null) {
      window.clearTimeout(dictationErrorTimerRef.current);
    }
    dictationErrorTimerRef.current = window.setTimeout(
      () => setDictationError(null),
      4500,
    );
  };

  const handleToggleDictation = async () => {
    // Synchronous in-flight guard. `dictating` only flips after getUserMedia
    // resolves, so two mic clicks in the same tick both passed the old check:
    // both capture started and the second handle overwrote the first, leaving
    // the microphone live with no way to stop it. A click during startup is
    // read as "stop": the startup path releases the handle it receives.
    if (dictationStartingRef.current) {
      dictationAbortRef.current = true;
      return;
    }
    if (dictating) {
      const handle = dictationRef.current;
      dictationRef.current = null;
      setDictating(false);
      setVoiceLevel(0);
      if (!handle) return;
      let result: DictationResult;
      try {
        result = await handle.stop();
      } catch {
        return;
      }
      if (result.mode === "speech-recognition") {
        // Live callbacks already streamed interim/final; reconcile the final.
        if (result.transcript) {
          const base = dictationBaseRef.current;
          setDraft(base ? `${base} ${result.transcript}` : result.transcript);
        }
        return;
      }
      // Recorder fallback -> cloud transcription.
      if (result.audioBase64) {
        try {
          const text = await transcribeAudio(
            result.audioBase64,
            result.mimeType ?? "audio/webm",
          );
          if (text) {
            const base = dictationBaseRef.current;
            setDraft(base ? `${base} ${text}` : text);
          }
        } catch {
          showDictationError("Could not transcribe your voice note. Please try again.");
        }
      }
      return;
    }

    dictationBaseRef.current = draft;
    dictationAbortRef.current = false;
    dictationStartingRef.current = true;
    setDictationStarting(true);
    setDictationError(null);
    try {
      const handle = await startDictation({
        onTranscript: (finalText, interimText) => {
          const spoken = [finalText, interimText].filter(Boolean).join(" ").trim();
          const base = dictationBaseRef.current;
          setDraft(spoken ? (base ? `${base} ${spoken}` : spoken) : base);
        },
        onLevel: (level) => {
          // Throttle rAF (~60fps) level updates to ~12fps for the waveform.
          const now = performance.now();
          if (now - lastLevelRef.current < 80 && level >= 0.05) return;
          lastLevelRef.current = now;
          setVoiceLevel(level);
        },
        onError: (message) => {
          const active = dictationRef.current;
          if (active) {
            dictationRef.current = null;
            setDictating(false);
            setVoiceLevel(0);
            void active.stop().catch(() => {});
          }
          showDictationError(message);
        },
      });
      if (dictationAbortRef.current) {
        // Stop requested while the mic was starting: release it and keep the
        // composer idle instead of leaking a live capture handle.
        dictationAbortRef.current = false;
        await handle.stop().catch(() => {});
        setDictating(false);
        setVoiceLevel(0);
        return;
      }
      dictationRef.current = handle;
      setDictating(true);
      setDictationError(null);
      textareaRef.current?.focus();
    } catch (err) {
      setDictating(false);
      setVoiceLevel(0);
      showDictationError(err instanceof Error ? err.message : "Could not start voice dictation.");
    } finally {
      dictationStartingRef.current = false;
      setDictationStarting(false);
    }
  };

  const selectedProject = selectedProjectId
    ? projects.find((p) => p.id === selectedProjectId) ?? null
    : null;

  // B04: intents ranked by live context (attachments, draft, thread,
  // project) — Compare/Summarize rise when files are staged.
  const rankedHomeIntents = useMemo(
    () =>
      rankHomeIntents({
        attachmentCount: currentAttachments.length,
        draftText: draft,
        messageCount: activeMessages.length,
        hasProject: Boolean(selectedProjectId),
      }),
    [currentAttachments.length, draft, activeMessages.length, selectedProjectId],
  );

  // B04: unfinished work first — saved drafts and streaming/recent threads
  // outrank placeholder empties (which are filtered out entirely below).
  const unfinishedItems = useMemo(() => {
    const candidates = [...conversations]
      .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
      .slice(0, 24);
    const draftTextById: Record<string, string> = {};
    const storage = getDraftStorage();
    for (const conversation of candidates) {
      try {
        draftTextById[conversation.id] = readComposerDraft(storage, conversation.id).text;
      } catch {
        draftTextById[conversation.id] = "";
      }
    }
    const streamingIds = [
      ...otherLocalAiStreamingIds,
      ...(isStreaming && activeConversationId ? [activeConversationId] : []),
    ];
    const rankOptions = { draftTextById, streamingConversationIds: streamingIds };
    return rankConversationsForHome(candidates, rankOptions)
      .filter(
        (conversation) =>
          conversation.id !== activeConversationId &&
          !isEmptyPlaceholderConversation(conversation, rankOptions),
      )
      .slice(0, 3)
      .map((conversation) => ({
        conversation,
        hasDraft: (draftTextById[conversation.id] ?? "").trim().length > 0,
        isStreaming: streamingIds.includes(conversation.id),
      }));
  }, [conversations, activeConversationId, getDraftStorage, otherLocalAiStreamingIds, isStreaming]);

  const activeConversationForContext = activeConversationId
    ? conversations.find((c) => c.id === activeConversationId) ?? null
    : null;
  const homeContextLabel = `${
    selectedProject?.name ??
    (activeConversationForContext?.project_id
      ? (projects.find((p) => p.id === activeConversationForContext.project_id)?.name ?? "Project")
      : "No project")
  } · ${selectedModel?.display_name ?? selectedModel?.model_id ?? "No model connected"}`;

  // Latest response for the quick panel's explicit Copy button. Subscribes
  // to nothing new while the panel is closed (selector returns "").
  const quickStreamingText = useKotobaStore((s) =>
    quickOpen && activeConversationId
      ? (s.streamingByConversation[activeConversationId]?.text ?? "")
      : "",
  );
  const quickResponseText = quickOpen
    ? quickStreamingText ||
      [...activeMessages].reverse().find((m) => m.role === "assistant")?.content ||
      null
    : null;

  // Slash-command popover: active only while the draft is `/` + a bare command
  // token. The moment the user types a space (i.e. starts the actual prompt)
  // the popover must close — otherwise Enter selects a command and wipes the
  // prompt the user just typed (P0).
  const slashQuery = draft.startsWith("/") ? draft.slice(1).split(/\s/)[0] ?? "" : null;
  const filteredSlash = useMemo(
    () => (slashQuery === null ? [] : filterSlashCommands(slashQuery)),
    [slashQuery],
  );
  const slashOpen =
    slashQuery !== null &&
    // `draft.slice(1)` is the command token plus whatever follows it; any
    // whitespace there means the user is writing prose, not choosing a command.
    !/\s/.test(draft.slice(1)) &&
    !popDismissed &&
    filteredSlash.length > 0;

  // @-Mention popover: active on '@' at start or after whitespace.
  const mentionStart = (() => {
    const idx = draft.lastIndexOf("@");
    if (idx === -1) return -1;
    if (idx > 0 && !/\s/.test(draft[idx - 1])) return -1;
    const after = draft.slice(idx + 1);
    if (/\s/.test(after)) return -1;
    return idx;
  })();
  const mentionQuery = mentionStart >= 0 ? draft.slice(mentionStart + 1) : null;
  const mentionItems = useMemo<MentionItem[]>(() => {
    if (mentionQuery === null) return [];
    const q = mentionQuery.trim().toLowerCase();
    const items: MentionItem[] = [
      ...projects.map<MentionItem>((p) => ({ key: `project:${p.id}`, kind: "project", label: p.name, sublabel: p.path ?? undefined })),
      ...skills.filter((s) => s.enabled).map<MentionItem>((s) => ({ key: `skill:${s.id}`, kind: "skill", label: s.name, sublabel: s.slug })),
      ...mcpServers.filter((m) => m.enabled).map<MentionItem>((m) => ({ key: `mcp:${m.id}`, kind: "mcp", label: m.name, sublabel: m.description || undefined })),
    ];
    if (!q) return items;
    return items.filter((i) => i.label.toLowerCase().includes(q) || (i.sublabel ?? "").toLowerCase().includes(q));
  }, [mentionQuery, projects, skills, mcpServers]);
  const mentionOpen = mentionQuery !== null && !popDismissed && !slashOpen && mentionItems.length > 0;

  // Keep skills fresh for the @-mention popover (best-effort).
  useEffect(() => {
    void refreshSkills().catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selectSlash = useCallback((cmd: SlashCommand) => {
    if (cmd.id === "plan") {
      setPlanMode(true);
      setDraft("");
    } else if (cmd.id === "research") {
      setDeepResearch(true);
      setDraft("");
    } else {
      setDraft(cmd.template);
    }
    setSlashIndex(0);
    setMentionIndex(0);
    setPopDismissed(false);
    textareaRef.current?.focus();
  }, []);

  const selectMention = useCallback((item: MentionItem) => {
    if (mentionStart < 0) return;
    setDraft(`${draft.slice(0, mentionStart)}@${item.label} `);
    setMentionIndex(0);
    setPopDismissed(false);
    textareaRef.current?.focus();
  }, [draft, mentionStart]);

  const handleInput = (e: React.ChangeEvent<HTMLTextAreaElement>) => {
    setDraft(e.target.value);
    setPopDismissed(false);
    setSlashIndex(0);
    setMentionIndex(0);
    // Gated: no scrollHeight layout read unless lines / wrap bucket changed.
    resizeTextareaIfNeeded(e.target, e.target.value);
  };

  const handleSubmit = async (overrideText?: string) => {
    const rawText = (overrideText ?? draft).trim();
    // `submittingRef` is the synchronous double-submit guard: two Enters (or an
    // Enter plus a click) land before state flips, which used to open two
    // turns or duplicate the queued prompt.
    if (!rawText || submittingRef.current) return;
    if (isStreaming && activeConversationId) {
      let queuedText = rawText;
      if (deepResearch) {
        queuedText = `[Deep Research Mode: run deep_research with multiple parallel queries, inspect key sources, and synthesize a cited report] ${queuedText}`;
      }
      if (planMode) {
        queuedText = `[PLAN_MODE]\n${queuedText}`;
      }
      submittingRef.current = true;
      try {
        const queued = enqueueFollowUp(activeConversationId, {
          rawText,
          text: queuedText,
          deepResearch,
          planMode,
        });
        if (!queued) return;
        setSubmitError(null);
        setDeepResearch(false);
        setPlanMode(false);
        setPopDismissed(false);
        setSlashIndex(0);
        setMentionIndex(0);
        cancelPendingDraft();
        lastLoadedDraftRef.current = null;
        setDraft("");
        clearComposerDraft(getDraftStorage(), draftKey);
        if (textareaRef.current) {
          textareaRef.current.style.height = "auto";
          lastAutoSizeRef.current = { lines: 1, wrapBucket: 0 };
        }
        triggerImpact();
      } finally {
        submittingRef.current = false;
      }
      return;
    }
    if (isStreaming) return;
    if (activeOtherLocalChat) {
      // Local AI is mid-answer in another chat. Keep the draft (including a
      // tapped suggestion) and let the banner explain, instead of starting a
      // turn the one-chat guard would reject.
      if (overrideText !== undefined) setDraft(rawText);
      nudgeLocalBusyBanner();
      textareaRef.current?.focus();
      return;
    }
    if (!hasUsableModel) {
      // Dead end avoided: keep the text (moving a suggestion into the draft so
      // it is not lost), surface a gentle notice, and open provider setup
      // instead of creating a conversation that can only fail.
      if (overrideText !== undefined) setDraft(rawText);
      setNoProviderNotice(true);
      onOpenProviders();
      return;
    }
    let text = rawText;
    if (deepResearch) {
      text = `[Deep Research Mode: run deep_research with multiple parallel queries, inspect key sources, and synthesize a cited report] ${text}`;
    }
    if (planMode) {
      text = `[PLAN_MODE]\n${text}`;
    }
    submittingRef.current = true;
    // Snapshot everything the optimistic clear removes, so a failed send can
    // put it all back exactly where the user left it.
    const previousDraft = draft;
    const previousDeepResearch = deepResearch;
    const previousPlanMode = planMode;
    const convIdBeforeSend = activeConversationId;
    const previousAttachments = convIdBeforeSend
      ? (attachmentsByConversation[convIdBeforeSend] ?? [])
      : [];
    setSubmitError(null);
    setDeepResearch(false);
    // Plan Mode is a one-shot prefix: leaving it on would trap every follow-up
    // in [PLAN_MODE] until the user noticed and toggled it off.
    setPlanMode(false);
    setPopDismissed(false);
    setSlashIndex(0);
    setMentionIndex(0);
    // Submit discards the draft: cancel any debounced write so it cannot
    // resurrect the just-sent text, then clear the stored slot directly.
    cancelPendingDraft();
    pendingHomeTransferRef.current = null;
    transferredToKeyRef.current = null;
    lastLoadedDraftRef.current = null;
    setDraft("");
    // Chips clear optimistically with the draft — the files stay attached to
    // the conversation in the backend either way.
    if (convIdBeforeSend && previousAttachments.length > 0) {
      useKotobaStore.setState((s) => ({
        attachmentsByConversation: {
          ...s.attachmentsByConversation,
          [convIdBeforeSend]: [],
        },
      }));
    }
    clearComposerDraft(getDraftStorage(), draftKey);
    if (textareaRef.current) {
      textareaRef.current.style.height = "auto";
      lastAutoSizeRef.current = { lines: 1, wrapBucket: 0 };
    }
    // Tactile confirmation that the turn actually left the composer.
    triggerImpact();
    try {
      let convId = convIdBeforeSend;
      if (!convId) {
        const title = rawText.length > 42 ? `${rawText.slice(0, 42)}…` : rawText;
        const created = await newConversation({ title, project_id: selectedProjectId });
        convId = created.id;
      }
      await sendMessage(convId, text);
    } catch (err) {
      // Nothing was sent: restore the draft, the chips and the composer modes
      // the optimistic clear took away, and say so inline rather than leaving
      // an empty composer and a silent failure.
      setDraft(previousDraft);
      setDeepResearch(previousDeepResearch);
      setPlanMode(previousPlanMode);
      if (convIdBeforeSend && previousAttachments.length > 0) {
        useKotobaStore.setState((s) => ({
          attachmentsByConversation: {
            ...s.attachmentsByConversation,
            [convIdBeforeSend]: previousAttachments,
          },
        }));
      }
      setSubmitError(
        err instanceof Error && err.message.trim()
          ? err.message.trim()
          : "Could not send your message — try again.",
      );
    } finally {
      submittingRef.current = false;
    }
  };

  const handleEditQueuedFollowUp = useCallback(
    (item: QueuedFollowUp) => {
      if (!activeConversationId) return;
      const removed = removeQueuedFollowUp(activeConversationId, item.id);
      if (!removed) return;
      const nextDraft = draft.trim()
        ? `${removed.rawText}\n${draft}`
        : removed.rawText;
      setDraft(nextDraft);
      if (removed.deepResearch) setDeepResearch(true);
      if (removed.planMode) setPlanMode(true);
      setPopDismissed(false);
      setSlashIndex(0);
      setMentionIndex(0);
      window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(nextDraft.length, nextDraft.length);
        resizeTextareaIfNeeded(el, nextDraft, true);
      });
    },
    [activeConversationId, draft, removeQueuedFollowUp, resizeTextareaIfNeeded],
  );

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (slashOpen) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSlashIndex((i) => (i + 1) % Math.max(1, filteredSlash.length));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setSlashIndex((i) => (i - 1 + Math.max(1, filteredSlash.length)) % Math.max(1, filteredSlash.length));
        return;
      }
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        const picked = filteredSlash[slashIndex] ?? filteredSlash[0];
        if (picked) selectSlash(picked);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setPopDismissed(true);
        return;
      }
    }
    if (mentionOpen) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setMentionIndex((i) => (i + 1) % Math.max(1, mentionItems.length));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setMentionIndex((i) => (i - 1 + Math.max(1, mentionItems.length)) % Math.max(1, mentionItems.length));
        return;
      }
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        const picked = mentionItems[mentionIndex] ?? mentionItems[0];
        if (picked) selectMention(picked);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setPopDismissed(true);
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSubmit();
    }
  };

  // B04: an intent chip prefills the composer in plain English (never a
  // slash command), switching Research/Plan modes only when the intent
  // calls for them, and never duplicating a starter already present.
  const applyHomeIntent = useCallback(
    (intent: HomeIntent) => {
      const wasEmpty = draft.trim().length === 0;
      const next = prefillDraftForIntent(draft, intent);
      setDraft(next);
      if (intent.mode === "deep-research") setDeepResearch(true);
      if (intent.mode === "plan") setPlanMode(true);
      setSelectedIntentId(intent.id);
      setPopDismissed(false);
      setSlashIndex(0);
      setMentionIndex(0);
      window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        const caret = wasEmpty ? intent.promptStarter.length : next.length;
        try {
          el.setSelectionRange(caret, caret);
        } catch {
          // Non-selectable input state — ignore.
        }
        resizeTextareaIfNeeded(el, next, true);
      });
    },
    [draft, resizeTextareaIfNeeded],
  );

  // B03: apply a quick-assistant handoff to the full workspace. Carries the
  // exact conversation, draft, selection, project, and model back without
  // sending a turn (no duplication) and without touching any live stream
  // in that conversation (streaming state lives in the store, untouched).
  const applyQuickHandoff = useCallback(
    (raw: unknown) => {
      const payload: QuickHandoffPayload = normalizeQuickHandoff(raw);
      const finalDraft = applyCapturedTextToDraft(
        payload.draft,
        payload.captured_texts.join("\n\n"),
      );
      if (payload.model_id) setSelectedModel(payload.model_id);
      setQuickFileNotice(
        payload.captured_file_names.length > 0
          ? `Captured files carried over by name: ${payload.captured_file_names.join(", ")} — attach them here if you still need them.`
          : null,
      );
      const snapshot = {
        text: finalDraft,
        selectionStart: payload.selectionStart,
        selectionEnd: payload.selectionEnd,
        selectedProjectId: payload.project_id,
        deepResearch: payload.deep_research,
        planMode: payload.plan_mode,
      };
      const targetKey = payload.conversation_id ?? HOME_DRAFT_KEY;
      writeComposerDraft(getDraftStorage(), targetKey, snapshot);
      if (payload.conversation_id && payload.conversation_id !== activeConversationId) {
        // Flush the pending draft into the OLD slot (its own key) before
        // switching — this can never overwrite the handoff snapshot above.
        flushDraft();
        setActiveConversation(payload.conversation_id);
        // The draft-load effect reads the snapshot just written (including
        // selection + project + modes) for the newly active conversation.
      } else {
        // Same composer: drop any debounced write of the pre-handoff draft
        // so it cannot overwrite the snapshot just written.
        cancelPendingDraft();
        // Mark the handoff snapshot as the loaded draft so the persist
        // effect recognizes it and does not re-save with a stale caret.
        lastLoadedDraftRef.current = {
          key: draftKey,
          text: finalDraft,
          selectedProjectId: payload.project_id,
          deepResearch: payload.deep_research,
          planMode: payload.plan_mode,
        };
        hydratedDraftKeyRef.current = draftKey;
        setDraft(finalDraft);
        setSelectedProjectId(payload.project_id);
        setDeepResearch(payload.deep_research);
        setPlanMode(payload.plan_mode);
      }
      setQuickOpen(false);
      window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        if (payload.selectionStart !== null || payload.selectionEnd !== null) {
          try {
            el.setSelectionRange(
              payload.selectionStart ?? finalDraft.length,
              payload.selectionEnd ?? payload.selectionStart ?? finalDraft.length,
            );
          } catch {
            // Non-selectable input state — ignore.
          }
        }
        resizeTextareaIfNeeded(el, finalDraft, true);
      });
    },
    [
      activeConversationId,
      cancelPendingDraft,
      draftKey,
      flushDraft,
      getDraftStorage,
      resizeTextareaIfNeeded,
      setActiveConversation,
      setSelectedModel,
    ],
  );

  // B02/B03: quick send goes through the exact same submit path as the
  // composer (modes, queueing while streaming, provider guard) — the
  // panel text becomes the override text, so nothing is sent twice.
  // Deliberately NOT memoized: handleSubmit is recreated per render by
  // design in this component and reads live composer state.
  const handleQuickSend = async (text: string) => {
    await handleSubmit(text);
  };

  // Create only, no menu/focus handling: the + menu closes + returns focus
  // *before* calling this.
  // The promise is fire-and-forget on purpose: closing and focusing must
  // not wait for the async create, which opens the studio when it lands.
  const handleQuickCreateStudio = (kind: string, label: string) => {
    void createNewArtifact({
      conversation_id: activeConversationId,
      kind,
      title: `Untitled ${label}`,
    });
  };

  // PDF Studio is reachable from Home at any time, including right after
  // onboarding before any conversation exists.
  const handleOpenPdf = () => {
    void openPdfFile().catch(() => {});
  };

  // The live browser needs network. In an air-gapped deployment the launcher
  // must not navigate to a public search page that can only time out: it opens
  // a calm inline notice instead of a dead end.
  const openLiveBrowser = useCallback(() => {
    if (airgapped) {
      setAirgapNotice(
        "The live browser is turned off in this air-gapped deployment. Local AI, PDFs, and your studios still work fully offline.",
      );
      return;
    }
    setAirgapNotice(null);
    openBrowserPane("https://duckduckgo.com");
  }, [airgapped, openBrowserPane]);

  const studioMenuItems = useMemo(
    () => [
      { kind: "doc", label: "Doc", icon: <FileText className="h-[15px] w-[15px]" strokeWidth={1.8} />, color: "var(--studio-doc)" },
      { kind: "slides", label: "Slides", icon: <Presentation className="h-[15px] w-[15px]" strokeWidth={1.8} />, color: "var(--studio-slides)" },
      { kind: "sheet", label: "Sheet", icon: <Table2 className="h-[15px] w-[15px]" strokeWidth={1.8} />, color: "var(--studio-sheet)" },
      { kind: "design", label: "Design", icon: <Palette className="h-[15px] w-[15px]" strokeWidth={1.8} />, color: "var(--studio-design)" },
      { kind: "whiteboard", label: "Whiteboard", icon: <PenTool className="h-[15px] w-[15px]" strokeWidth={1.8} />, color: "var(--studio-whiteboard)" },
    ],
    [],
  );

  // B04: Home no longer repeats studio choices — the binder rail and the
  // composer + menu own studio creation; Home surfaces intent chips.

  const hasDraft = draft.trim().length > 0;
  const projectIconOnly = compact || composerWidth < 460;
  const modelNarrow = composerWidth <= 320;
  // The context ring is telemetry, not a control the user must reach: in the
  // tightest layouts (a studio split at ~300px) the guaranteed space goes to
  // the model picker, mic and send instead.
  const showContextRing = composerWidth >= 340;
  // At narrow pane widths a 224px left-anchored menu overflows the pane's
  // overflow-hidden clip; centre it under its trigger instead. Wide layouts
  // keep the original left alignment, and the left tool group collapses to
  // icon-only so the + and Project triggers themselves stay reachable.
  const menuNarrow = composerWidth < 420;
  const menuAlignClass = menuNarrow ? "left-1/2 -translate-x-1/2" : "left-0";
  const artifactGridCols =
    composerWidth >= 560
      ? "grid-cols-3"
      : composerWidth >= 380
        ? "grid-cols-2"
        : "grid-cols-1";

  const activeTheme = useActiveTheme();

  // Prefer opening above the composer in thread and split-pane layouts.
  const popoverPlacement = showThread || compact ? "top" : "bottom";

  // Measure one open Create/Project menu against its actual clip bounds and
  // constrain it to the room that is really there. Runs before paint on open
  // (layout effect) and on resize/scroll via rAF, and only writes classes/
  // inline size — it never calls focus(), so keyboard focus is preserved.
  const syncMenuLayout = useCallback(
    (which: "plus" | "project") => {
      const wrapper = which === "plus" ? plusMenuRef.current : projectMenuRef.current;
      const trigger = which === "plus" ? plusTriggerRef.current : projectTriggerRef.current;
      if (!wrapper || !trigger) return;
      const menuEl = wrapper.querySelector('[role="menu"]') as HTMLElement | null;
      if (!menuEl) return;
      const triggerRect = trigger.getBoundingClientRect();
    const bounds = getVisibleBounds(trigger);
      const naturalRef =
        which === "plus" ? plusMenuNaturalHeightRef : projectMenuNaturalHeightRef;
      const decidedRef =
        which === "plus" ? plusPlacementDecidedRef : projectPlacementDecidedRef;
      const setPlacement =
        which === "plus" ? setPlusMenuPlacement : setProjectMenuPlacement;
      const setMaxHeight =
        which === "plus" ? setPlusMenuMaxHeight : setProjectMenuMaxHeight;
      const setLeft = which === "plus" ? setPlusMenuLeft : setProjectMenuLeft;
      const placement = which === "plus" ? plusMenuPlacement : projectMenuPlacement;
      const maxHeight = which === "plus" ? plusMenuMaxHeight : projectMenuMaxHeight;
      const menuLeft = which === "plus" ? plusMenuLeft : projectMenuLeft;
      // First measurement after open happens with the max-height cleared
      // (reset on close), so offsetHeight is the menu's natural height.
      if (naturalRef.current === 0) {
        naturalRef.current = menuEl.offsetHeight;
      }
      const naturalHeight = naturalRef.current;
      // Gaps keep the previous offsets: below = top-[38px] on a 32px
      // trigger (6px gap), above = bottom-[40px] (8px gap).
      const spaceAbove = triggerRect.top - 8 - bounds.top;
      const spaceBelow = bounds.bottom - (triggerRect.bottom + 6);
      let available: number;
      if (!decidedRef.current) {
        const preferred: MenuPlacement = showThread || compact ? "top" : "bottom";
        const preferredSpace = preferred === "top" ? spaceAbove : spaceBelow;
        if (preferredSpace >= naturalHeight) {
          setPlacement(preferred);
          available = preferredSpace;
        } else {
          // Preferred side does not fit fully: take the side with more room
          // (capped below if neither fits).
          const flipped: MenuPlacement = spaceAbove >= spaceBelow ? "top" : "bottom";
          setPlacement(flipped);
          available = flipped === "top" ? spaceAbove : spaceBelow;
        }
        decidedRef.current = true;
      } else {
        available = placement === "top" ? spaceAbove : spaceBelow;
      }
      const nextMax =
        naturalHeight <= available ? null : Math.max(48, Math.floor(available));
      if (nextMax !== maxHeight) setMaxHeight(nextMax);
      // Horizontal: clamp the (possibly centred) menu inside the same bounds
      // so narrow panes (e.g. 290px studio companion) cannot slide it under
      // the pane clip. Unclamped menus keep the previous classes untouched.
      const menuWidth = menuEl.offsetWidth;
      const wrapperRect = wrapper.getBoundingClientRect();
      const desired = menuNarrow
        ? wrapperRect.left + wrapperRect.width / 2 - menuWidth / 2
        : wrapperRect.left;
      const minLeft = bounds.left + 8;
      const maxLeft = Math.max(minLeft, bounds.right - 8 - menuWidth);
      const clamped = Math.min(Math.max(desired, minLeft), maxLeft);
      const nextLeft = clamped === desired ? null : clamped - wrapperRect.left;
      if (nextLeft !== menuLeft) setLeft(nextLeft);
    },
    [
      showThread,
      compact,
      menuNarrow,
      plusMenuPlacement,
      projectMenuPlacement,
      plusMenuMaxHeight,
      projectMenuMaxHeight,
      plusMenuLeft,
      projectMenuLeft,
    ],
  );

  useLayoutEffect(() => {
    if (plusMenuOpen) {
      syncMenuLayout("plus");
    } else {
      plusPlacementDecidedRef.current = false;
      plusMenuNaturalHeightRef.current = 0;
      if (plusMenuMaxHeight !== null) setPlusMenuMaxHeight(null);
      if (plusMenuLeft !== null) setPlusMenuLeft(null);
    }
    if (projectMenuOpen) {
      syncMenuLayout("project");
    } else {
      projectPlacementDecidedRef.current = false;
      projectMenuNaturalHeightRef.current = 0;
      if (projectMenuMaxHeight !== null) setProjectMenuMaxHeight(null);
      if (projectMenuLeft !== null) setProjectMenuLeft(null);
    }
  }, [
    plusMenuOpen,
    projectMenuOpen,
    syncMenuLayout,
    plusMenuMaxHeight,
    plusMenuLeft,
    projectMenuMaxHeight,
    projectMenuLeft,
  ]);

  useEffect(() => {
    if (!plusMenuOpen && !projectMenuOpen) return;
    let raf = 0;
    const schedule = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        if (plusMenuOpen) syncMenuLayout("plus");
        if (projectMenuOpen) syncMenuLayout("project");
      });
    };
    window.addEventListener("resize", schedule);
    // Capture catches scrolls from the home-desk scroll ancestor and any
    // inner menu scroll; either way the trigger/bounds are re-measured.
    window.addEventListener("scroll", schedule, { passive: true, capture: true });
    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
    };
  }, [plusMenuOpen, projectMenuOpen, syncMenuLayout]);

  const plusMenuPosClass = plusMenuPlacement === "bottom" ? "top-[38px]" : "bottom-[40px]";
  const projectMenuPosClass =
    projectMenuPlacement === "bottom" ? "top-[38px]" : "bottom-[40px]";
  const plusMenuHorizClass = plusMenuLeft === null ? menuAlignClass : "";
  const projectMenuHorizClass = projectMenuLeft === null ? menuAlignClass : "";

  const composerBlock = (
    <div
      ref={composerRef}
      data-testid="composer-card"
      data-streaming={isStreaming ? "true" : undefined}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      className="ap-glass ap-composer-port relative z-30 w-full"
    >
      {showComposerWren && (
        <ComposerWren
          typing={draft.trim().length > 0}
          streaming={isStreaming}
          working={wrenWatchingAgent}
          hasError={Boolean(error || activeStreamError)}
        />
      )}

      {/* Hidden file picker for the (now enabled) Attach file action */}
      <input
        ref={fileInputRef}
        type="file"
        multiple
        accept=".pdf,.docx,.xlsx,.pptx,.csv,.md,.txt,.json,.png,.jpg,.jpeg,.webp"
        data-testid="attach-file-input"
        aria-label="Attach files"
        className="hidden"
        onChange={(e) => {
          void handleAttachFiles(e.target.files);
          e.target.value = "";
        }}
      />

      {/* Drag-and-drop overlay */}
      {isDraggingFiles && (
        <div
          data-testid="composer-drop-overlay"
          aria-hidden="true"
          className="pointer-events-none absolute inset-0 z-40 flex items-center justify-center rounded-[12px]"
          style={{
            backgroundColor: "var(--accent-soft)",
            border: "1px dashed var(--accent)",
          }}
        >
          <span className="text-[13px] leading-[18px] font-medium" style={{ color: "var(--ink)" }}>
            Drop files to attach
          </span>
        </div>
      )}

      {/* Local AI runs one chat at a time: say which chat has the turn and
          offer the two things a person actually wants to do next. */}
      {activeOtherLocalChat && (
        <div
          id="local-ai-busy-banner"
          role="status"
          aria-live="polite"
          data-testid="local-ai-busy-banner"
          data-nudged={localBusyNudged ? "true" : undefined}
          className="mx-[10px] mt-[10px] flex flex-wrap items-center justify-between gap-x-[12px] gap-y-[8px] rounded-[8px] px-[11px] py-[9px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--accent-soft)",
            color: "var(--ink)",
            border: `1px solid ${localBusyNudged ? "var(--accent)" : "var(--border-strong)"}`,
            boxShadow: localBusyNudged ? "0 0 0 3px var(--accent-soft)" : "none",
            transition: "border-color 140ms ease-out, box-shadow 140ms ease-out",
          }}
        >
          <span className="min-w-[220px] flex-1">
            Local AI is finishing another chat — it answers one chat at a time on your PC.
            {activeOtherLocalChat.title !== "another chat" && (
              <span
                className="mt-[1px] block break-words text-[11.5px] leading-[16px]"
                style={{ color: "var(--muted)" }}
              >
                In “{activeOtherLocalChat.title}”
              </span>
            )}
          </span>
          <span className="flex shrink-0 flex-wrap items-center gap-[6px]">
            <button
              type="button"
              onClick={() => setActiveConversation(activeOtherLocalChat.id)}
              data-testid="local-ai-busy-goto"
              className="kt-btn-primary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
            >
              Go to active chat
            </button>
            <button
              type="button"
              onClick={() => void cancelStream(activeOtherLocalChat.id)}
              data-testid="local-ai-busy-stop"
              className="kt-btn-secondary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              Stop other chat
            </button>
          </span>
        </div>
      )}

      {/* Attached file chips, right above the composer textarea */}
      {currentAttachments.length > 0 && (
        <div data-testid="composer-attachments" className="flex flex-wrap gap-[6px] px-[12px] pt-[10px]">
          {currentAttachments.map((att) => (
            <span
              key={att.id}
              data-testid="attachment-chip"
              className="flex max-w-[240px] items-center gap-[6px] rounded-[999px] py-[3px] pl-[8px] pr-[4px] text-[12px] leading-[16px]"
              style={{
                backgroundColor: "var(--surface-2)",
                border: "1px solid var(--border)",
                color: "var(--ink)",
              }}
            >
              {att.image_base64 ? (
                <img
                  src={att.image_base64.startsWith("data:") ? att.image_base64 : `data:${att.mime_type || "image/png"};base64,${att.image_base64}`}
                  alt=""
                  aria-hidden="true"
                  data-testid="attachment-thumbnail"
                  width={28}
                  height={28}
                  draggable={false}
                  className="h-[28px] w-[28px] shrink-0 rounded-[6px] object-cover"
                  style={{ border: "1px solid var(--border)" }}
                />
              ) : (
                <Paperclip className="h-[12px] w-[12px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
              )}
              <span className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{att.filename}</span>
              <span className="shrink-0" style={{ color: "var(--muted)" }}>{formatByteSize(att.byte_size)}</span>
              <button
                type="button"
                onClick={() => void removeAttachment(att.id, activeConversationId ?? undefined)}
                aria-label={`Remove ${att.filename}`}
                title={`Remove ${att.filename}`}
                className="kt-btn-icon flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-full text-[13px] leading-[16px]"
              >
                ×
              </button>
            </span>
          ))}
        </div>
      )}

      {showVisionWarning && (
        <div
          role="status"
          data-testid="vision-unsupported-warning"
          className="mx-[10px] mt-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{ backgroundColor: "var(--bg-elevated)", color: "var(--ink-secondary)", border: "1px solid var(--border-strong)" }}
        >
          {visionUnsupportedWarning(selectedModel?.display_name ?? selectedModel?.model_id)}
        </div>
      )}

      {earlierImageAttachments.length > 0 && (
        <div
          role="status"
          data-testid="earlier-image-references"
          className="mx-[10px] mt-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{ backgroundColor: "var(--bg-elevated)", color: "var(--ink-secondary)", border: "1px solid var(--border-strong)" }}
        >
          Earlier image{earlierImageAttachments.length > 1 ? "s" : ""} in this chat:{" "}
          {earlierImageAttachments.map((att) => att.filename).join(", ")}. They are re-sent as part
          of the conversation history — mention the one you mean by name (for example{" "}
          “{earlierImageAttachments[0].filename}”) and the model will use that context.
        </div>
      )}

      {fileFeedback.length > 0 && (
        <div
          data-testid="attachment-feedback"
          className="mx-[10px] mt-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{ backgroundColor: "var(--bg-elevated)", color: "var(--ink-secondary)", border: "1px solid var(--border-strong)" }}
        >
          <div className="flex items-center justify-between gap-[8px]">
            <span data-testid="attachment-feedback-summary" className="font-medium" style={{ color: "var(--ink)" }}>
              {summarizeAttachmentFeedback(fileFeedback).label || "Files"}
            </span>
            <button
              type="button"
              onClick={dismissAllFeedback}
              data-testid="attachment-feedback-dismiss-all"
              className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
            >
              Dismiss all
            </button>
          </div>
          <div className="mt-[4px] flex flex-col gap-[4px]">
            {fileFeedback.map((entry) => (
              <div
                key={entry.id}
                data-testid="attachment-feedback-entry"
                data-state={entry.state}
                className="flex flex-wrap items-center gap-[6px]"
              >
                <span className="font-medium" style={{ color: "var(--ink)" }}>{entry.filename}</span>
                <span style={{ color: "var(--muted)" }}>{formatByteSize(entry.byteSize)}</span>
                <span
                  data-testid="attachment-feedback-state"
                  className="rounded-[999px] px-[6px] py-[1px] text-[10.5px] leading-[14px] font-medium"
                  style={{
                    backgroundColor:
                      entry.state === "ready" ? "var(--surface-2)" : entry.state === "failed" ? "var(--danger-bg)" : "var(--surface-2)",
                    color: entry.state === "failed" ? "var(--danger)" : "var(--ink-secondary)",
                    border: "1px solid var(--border)",
                  }}
                >
                  {entry.state === "partial"
                    ? "attached with warning"
                    : entry.state === "skipped"
                      ? "skipped"
                      : entry.state}
                </span>
                <span className="min-w-0 basis-full">{entry.message}</span>
                {entry.state === "failed" && entry.action === "resize-image" && (
                  <button
                    type="button"
                    onClick={() => void resizeFeedbackEntry(entry.id)}
                    data-testid="attachment-resize"
                    className="kt-btn-primary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
                  >
                    Resize &amp; attach
                  </button>
                )}
                {entry.state === "failed" && (
                  <button
                    type="button"
                    onClick={() => void retryFeedbackEntry(entry.id)}
                    data-testid="attachment-retry"
                    className="kt-btn-secondary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
                    style={{ border: "1px solid var(--border-strong)" }}
                  >
                    Retry
                  </button>
                )}
                {entry.action === "open-pdf-studio" && (
                  <button
                    type="button"
                    onClick={() => void openPdfFile()}
                    data-testid="attachment-open-pdf-studio"
                    className="kt-btn-secondary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
                    style={{ border: "1px solid var(--border-strong)" }}
                  >
                    Open in PDF Studio
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => dismissFeedbackEntry(entry.id)}
                  data-testid="attachment-feedback-dismiss"
                  className="kt-btn-secondary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
                  style={{ border: "1px solid var(--border-strong)" }}
                >
                  Dismiss
                </button>
              </div>
            ))}
          </div>
        </div>
      )}

      {attachError && (
        <div
          role="alert"
          data-testid="attach-error-toast"
          className="mx-[10px] mt-[8px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            border: "1px solid var(--danger)",
          }}
        >
          <span className="min-w-0">{attachError}</span>
          <button
            type="button"
            onClick={() => setAttachError(null)}
            aria-label="Dismiss attach error"
            className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
          >
            Dismiss
          </button>
        </div>
      )}

      {attachmentsError && (
        <div
          role="status"
          data-testid="attachments-load-error"
          className="mx-[10px] mt-[8px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--bg-elevated)",
            color: "var(--ink-secondary)",
            border: "1px solid var(--border-strong)",
          }}
        >
          <span className="min-w-0">
            Could not load this chat's files: {attachmentsError}
          </span>
          <span className="flex shrink-0 items-center gap-[4px]">
            <button
              type="button"
              onClick={retryLoadMessages}
              className="kt-btn-secondary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
            >
              Retry
            </button>
            <button
              type="button"
              onClick={() => setAttachmentsError(null)}
              aria-label="Dismiss file load error"
              className="kt-btn-secondary flex h-[22px] items-center px-[6px] text-[11px] leading-[16px] font-medium"
            >
              Dismiss
            </button>
          </span>
        </div>
      )}

      {noProviderNotice && !hasUsableModel && (
        <div
          role="status"
          data-testid="no-provider-notice"
          className="mx-[10px] mt-[8px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--accent-soft)",
            color: "var(--ink)",
            border: "1px solid var(--border-strong)",
          }}
        >
          <span className="min-w-0">
            Connect an AI to start chatting. Your draft is saved.
          </span>
          <button
            type="button"
            onClick={onOpenProviders}
            data-testid="no-provider-connect"
            className="kt-btn-primary flex h-[24px] shrink-0 items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
          >
            Connect an AI
          </button>
        </div>
      )}

      {airgapNotice && (
        <div
          role="status"
          data-testid="airgap-browser-notice"
          className="mx-[10px] mt-[8px] flex items-start justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--bg-elevated)",
            color: "var(--ink-secondary)",
            border: "1px solid var(--border-strong)",
          }}
        >
          <span className="min-w-0">{airgapNotice}</span>
          <button
            type="button"
            onClick={() => setAirgapNotice(null)}
            aria-label="Dismiss offline notice"
            className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
          >
            Dismiss
          </button>
        </div>
      )}

      {submitError && (
        <div
          role="alert"
          data-testid="submit-error-toast"
          className="mx-[10px] mt-[8px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            border: "1px solid var(--danger)",
          }}
        >
          <span className="min-w-0">
            {submitError} Your draft is back in the composer.
          </span>
          <button
            type="button"
            onClick={() => setSubmitError(null)}
            aria-label="Dismiss send error"
            className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
          >
            Dismiss
          </button>
        </div>
      )}

      {queuedFollowUps.length > 0 && activeConversationId && (
        <div
          data-testid="queued-followups-strip"
          role="status"
          aria-live="polite"
          className="mx-[10px] mt-[8px] flex flex-col gap-[6px] rounded-[8px] px-[10px] py-[8px]"
          style={{
            backgroundColor: "var(--bg-elevated)",
            border: "1px solid var(--border)",
            color: "var(--ink)",
          }}
        >
          {queuedFollowUps.map((item, idx) => {
            const isPaused = item.status !== "pending";
            const isError = item.status === "paused_error";
            return (
              <div
                key={item.id}
                data-testid="queued-followup-item"
                data-status={item.status}
                className={`flex flex-wrap items-start justify-between gap-x-[10px] gap-y-[6px] ${
                  idx > 0 ? "border-t pt-[6px]" : ""
                }`}
                style={{ borderColor: idx > 0 ? "var(--border)" : undefined }}
              >
                <div className="min-w-[160px] flex-1">
                  <div className="flex flex-wrap items-center gap-[6px] text-[11px] leading-[15px] font-medium">
                    <span
                      className="inline-block h-[6px] w-[6px] shrink-0 rounded-full"
                      style={{
                        backgroundColor: isError ? "var(--danger)" : "var(--accent)",
                      }}
                      aria-hidden="true"
                    />
                    <span
                      style={{
                        color: isError ? "var(--danger)" : "var(--muted)",
                      }}
                    >
                      {isError
                        ? "Not sent"
                        : item.status === "paused_cancelled"
                          ? "Paused"
                          : queuedFollowUps.length > 1
                            ? `Queued (${idx + 1} of ${queuedFollowUps.length})`
                            : "Queued next"}
                    </span>
                    {item.reason && (
                      <span className="truncate" style={{ color: "var(--muted)" }}>
                        · {item.reason}
                      </span>
                    )}
                  </div>
                  <p
                    className="mt-[2px] line-clamp-2 break-words text-[12.5px] leading-[17px]"
                    style={{ color: "var(--ink)" }}
                  >
                    {item.rawText}
                  </p>
                </div>
                <div className="flex shrink-0 flex-wrap items-center gap-[4px]">
                  <button
                    type="button"
                    data-testid="queued-followup-edit"
                    onClick={() => handleEditQueuedFollowUp(item)}
                    className="kt-btn-secondary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
                    style={{
                      backgroundColor: "var(--surface)",
                      border: "1px solid var(--border)",
                      color: "var(--ink)",
                    }}
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    data-testid="queued-followup-cancel"
                    onClick={() => removeQueuedFollowUp(activeConversationId, item.id)}
                    className="kt-btn-secondary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
                    style={{
                      backgroundColor: "var(--surface)",
                      border: "1px solid var(--border)",
                      color: "var(--muted)",
                    }}
                  >
                    Cancel
                  </button>
                  {idx === 0 && isStreaming && (
                    <button
                      type="button"
                      data-testid="queued-followup-stop-and-send"
                      onClick={() => void stopAndSendFollowUp(activeConversationId, item.id)}
                      className="kt-btn-primary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
                    >
                      Stop and send
                    </button>
                  )}
                  {idx === 0 && !isStreaming && (
                    <button
                      type="button"
                      data-testid="queued-followup-retry"
                      onClick={() => void retryQueuedFollowUp(activeConversationId, item.id)}
                      className="kt-btn-primary flex h-[24px] items-center px-[8px] text-[11.5px] leading-[16px] font-medium"
                    >
                      {isError || isPaused ? "Retry" : "Send now"}
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      <ComposerTextarea
        ref={textareaRef}
        value={draft}
        onChange={handleInput}
        onKeyDown={handleKeyDown}
        onPaste={handlePaste}
        placeholder={
          !hasUsableModel
            ? "Connect an AI to start chatting..."
            : showThread || compact
              ? `Reply or ask ${activeTheme.identity?.agentName ?? "Kotoba"} anything…`
              : (activeTheme.identity?.composerPlaceholder ?? "Ask anything…")
        }
        minHeightClass={showThread || compact ? "min-h-[48px]" : "min-h-[64px]"}
      />

      {/* Active composer modes, always as one labelled, removable chip per
          mode: no icon-only pills, and a mode can never be stuck on by
          accident because the chip itself is the off switch. */}
      {(deepResearch || planMode) && (
        <div
          data-testid="composer-mode-chips"
          className="flex flex-wrap items-center gap-[6px] px-[12px] pb-[4px]"
        >
          {deepResearch && (
            <span
              data-testid="composer-mode-chip-research"
              className="flex items-center gap-[6px] rounded-[999px] py-[2px] pl-[8px] pr-[3px] text-[11.5px] leading-[16px] font-medium"
              style={{
                backgroundColor: "var(--accent-soft)",
                color: "var(--ink)",
                border: "1px solid var(--accent)",
              }}
            >
              <Sparkles
                className="h-[12px] w-[12px] shrink-0"
                strokeWidth={1.75}
                style={{ color: "var(--accent)" }}
                aria-hidden="true"
              />
              <span className="whitespace-nowrap">Research the web</span>
              <button
                type="button"
                onClick={() => setDeepResearch(false)}
                aria-label="Turn off web research"
                title="Turn off web research"
                data-testid="composer-mode-chip-research-remove"
                className="kt-btn-icon flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full text-[12px] leading-[14px]"
              >
                ×
              </button>
            </span>
          )}
          {planMode && (
            <span
              data-testid="composer-mode-chip-plan"
              className="flex items-center gap-[6px] rounded-[999px] py-[2px] pl-[8px] pr-[3px] text-[11.5px] leading-[16px] font-medium"
              style={{
                backgroundColor: "var(--accent-soft)",
                color: "var(--ink)",
                border: "1px solid var(--accent)",
              }}
            >
              <Target
                className="h-[12px] w-[12px] shrink-0"
                strokeWidth={1.75}
                style={{ color: "var(--accent)" }}
                aria-hidden="true"
              />
              <span className="whitespace-nowrap">Make a plan first</span>
              <button
                type="button"
                onClick={() => setPlanMode(false)}
                aria-label="Turn off plan mode"
                title="Turn off plan mode"
                data-testid="composer-mode-chip-plan-remove"
                className="kt-btn-icon flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full text-[12px] leading-[14px]"
              >
                ×
              </button>
            </span>
          )}
        </div>
      )}

      {/* Slash-command popover (typing \"/\" at start) */}
      {slashOpen && (
        <div
          role="listbox"
          aria-label="Slash commands"
          data-testid="slash-command-popover"
          className="absolute left-[12px] right-[12px] z-40 mx-auto w-auto max-w-[420px] rounded-[10px] p-[4px]"
          style={{
            bottom: "calc(100% + 8px)",
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
          }}
        >
          <div className="flex items-center gap-[6px] px-[8px] py-[6px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
            <Command className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Commands — ↑↓ to navigate, Enter to select, Esc to close</span>
          </div>
          {filteredSlash.map((cmd, idx) => (
            <button
              key={cmd.id}
              type="button"
              role="option"
              aria-selected={idx === slashIndex}
              data-testid={`slash-command-${cmd.id}`}
              onMouseEnter={() => setSlashIndex(idx)}
              onClick={() => selectSlash(cmd)}
              className="kt-transition flex h-[34px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px]"
              style={{
                backgroundColor: idx === slashIndex ? "var(--surface-hover)" : "transparent",
                color: "var(--ink)",
              }}
            >
              <span className="font-mono-code font-medium">{cmd.label}</span>
              <span className="truncate text-[12px]" style={{ color: "var(--muted)" }}>{cmd.hint}</span>
            </button>
          ))}
        </div>
      )}

      {/* @-Mention popover (mounted projects, enabled skills, enabled MCP) */}
      {mentionOpen && (
        <div
          role="listbox"
          aria-label="Mention context"
          data-testid="mention-popover"
          className="absolute left-[12px] right-[12px] z-40 mx-auto w-auto max-w-[420px] rounded-[10px] p-[4px]"
          style={{
            bottom: "calc(100% + 8px)",
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
          }}
        >
          <div className="flex items-center gap-[6px] px-[8px] py-[6px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
            <AtSign className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Mention — ↑↓ to navigate, Enter to insert, Esc to close</span>
          </div>
          <div className="max-h-[240px] overflow-y-auto">
            {mentionItems.map((item, idx) => (
              <button
                key={item.key}
                type="button"
                role="option"
                aria-selected={idx === mentionIndex}
                data-testid={`mention-${item.kind}-${item.label}`}
                onMouseEnter={() => setMentionIndex(idx)}
                onClick={() => selectMention(item)}
                className="kt-transition flex h-[34px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px]"
                style={{
                  backgroundColor: idx === mentionIndex ? "var(--surface-hover)" : "transparent",
                  color: "var(--ink)",
                }}
              >
                <span className="flex min-w-0 items-center gap-[8px]">
                  <span
                    className="shrink-0 rounded-full px-[6px] py-[1px] text-[10px] leading-[13px] font-semibold uppercase tracking-[0.04em]"
                    style={{
                      backgroundColor: item.kind === "project" ? "var(--accent-soft)" : item.kind === "skill" ? "var(--presence-soft)" : "var(--surface-2)",
                      color: "var(--ink-secondary)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    {item.kind}
                  </span>
                  <span className="truncate font-medium">@{item.label}</span>
                </span>
                {item.sublabel ? (
                  <span className="max-w-[160px] truncate text-[12px]" style={{ color: "var(--muted)" }}>{item.sublabel}</span>
                ) : null}
              </button>
            ))}
            {mentionItems.length === 0 && (
              <div className="px-[8px] py-[8px] text-[12px] leading-[16px]" style={{ color: "var(--muted)" }}>
                No matching projects, skills, or servers.
              </div>
            )}
          </div>
        </div>
      )}

      {/* Non-blocking voice/dictation error toast */}
      {dictationError && (
        <div
          role="alert"
          data-testid="voice-error-toast"
          className="mx-[10px] mb-[4px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            border: "1px solid var(--danger)",
          }}
        >
          <span className="min-w-0">{dictationError}</span>
          <button
            type="button"
            onClick={() => setDictationError(null)}
            aria-label="Dismiss voice error"
            className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
          >
            Dismiss
          </button>
        </div>
      )}

      {/* Clean single-row tool lane. Two groups only: compose tools on the
          left, model + voice + send on the right. `min-w-0` on both and
          `shrink-0` on the right group means the left group gives up its
          labels first, so the model picker, mic and send never collide
          with the + / Project triggers at 800x700 or 600x540. */}
      <div className="kt-composer-tools flex h-[44px] min-w-0 items-center justify-between gap-[8px] px-[10px]">
        <div className="flex min-w-0 flex-1 items-center gap-[4px]">
          <div className="relative shrink-0" ref={plusMenuRef} onBlur={plusMenu.onWrapperBlur}>
            <button
              ref={plusTriggerRef}
              type="button"
              onClick={plusMenu.onTriggerClick}
              onKeyDown={plusMenu.onTriggerKeyDown}
              aria-label="Create artifact or open browser"
              title="Create artifact or open browser"
              aria-haspopup="menu"
              aria-expanded={plusMenuOpen}
              aria-controls={PLUS_MENU_ID}
              className="kt-btn-icon flex h-[32px] w-[32px] items-center justify-center"
            >
              <Plus className="h-4 w-4" strokeWidth={1.8} />
            </button>

            {plusMenuOpen && (
              <div
                id={PLUS_MENU_ID}
                role="menu"
                aria-label="Create or attach"
                onKeyDown={plusMenu.onMenuKeyDown}
                className={`absolute ${plusMenuPosClass} ${plusMenuHorizClass} z-40 w-[224px] max-w-[calc(100vw-16px)] rounded-[8px] p-[4px]`}
                style={{
                  backgroundColor: "var(--surface-solid)",
                  border: "1px solid var(--border-strong)",
                  boxShadow: "var(--shadow-floating)",
                  left: plusMenuLeft === null ? undefined : plusMenuLeft,
                  maxHeight: plusMenuMaxHeight ?? undefined,
                  overflowY: plusMenuMaxHeight !== null ? "auto" : undefined,
                }}
              >
                <button
                  {...plusMenu.getItemProps(0)}
                  type="button"
                  role="menuitem"
                  data-testid="attach-file-btn"
                  onClick={() => {
                    plusMenu.closeWithFocusReturn();
                    fileInputRef.current?.click();
                  }}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Paperclip className="h-4 w-4 shrink-0" strokeWidth={1.75} aria-hidden="true" />
                  <span>Attach file</span>
                </button>
                <button
                  {...plusMenu.getItemProps(1)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    plusMenu.closeWithFocusReturn();
                    openLiveBrowser();
                  }}
                  data-testid="toggle-browser-btn"
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Globe
                    className="h-4 w-4 shrink-0"
                    strokeWidth={1.75}
                    style={{ color: "var(--studio-sheet)" }}
                    aria-hidden="true"
                  />
                  <span>Live browser</span>
                </button>
                <button
                  {...plusMenu.getItemProps(2)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    plusMenu.closeWithFocusReturn();
                    handleOpenPdf();
                  }}
                  data-testid="plus-open-pdf"
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <FileType2
                    className="h-4 w-4 shrink-0"
                    strokeWidth={1.75}
                    style={{ color: "var(--studio-doc)" }}
                    aria-hidden="true"
                  />
                  <span>Open PDF</span>
                </button>
                <button
                  {...plusMenu.getItemProps(3)}
                  type="button"
                  role="menuitemcheckbox"
                  aria-checked={deepResearch}
                  aria-label="Research the web"
                  data-testid="plus-research-mode"
                  onClick={() => setDeepResearch((on) => !on)}
                  title="Looks things up across the web, checks the sources, and writes a cited answer"
                  className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex min-w-0 items-center gap-[8px]">
                    <Sparkles
                      className="h-4 w-4 shrink-0"
                      strokeWidth={1.75}
                      style={{ color: deepResearch ? "var(--accent)" : "var(--muted)" }}
                      aria-hidden="true"
                    />
                    <span className="truncate">Research the web</span>
                  </span>
                  {deepResearch && (
                    <Check
                      className="h-[14px] w-[14px] shrink-0"
                      strokeWidth={2}
                      style={{ color: "var(--accent)" }}
                      aria-hidden="true"
                    />
                  )}
                </button>
                <button
                  {...plusMenu.getItemProps(4)}
                  type="button"
                  role="menuitemcheckbox"
                  aria-checked={planMode}
                  aria-label="Make a plan first"
                  data-testid="plus-plan-mode"
                  onClick={() => setPlanMode((on) => !on)}
                  title="Kotoba drafts a plan first — you approve it before anything runs"
                  className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex min-w-0 items-center gap-[8px]">
                    <Target
                      className="h-4 w-4 shrink-0"
                      strokeWidth={1.75}
                      style={{ color: planMode ? "var(--accent)" : "var(--muted)" }}
                      aria-hidden="true"
                    />
                    <span className="truncate">Make a plan first</span>
                  </span>
                  {planMode && (
                    <Check
                      className="h-[14px] w-[14px] shrink-0"
                      strokeWidth={2}
                      style={{ color: "var(--accent)" }}
                      aria-hidden="true"
                    />
                  )}
                </button>
                <div
                  role="separator"
                  aria-orientation="horizontal"
                  className="my-[4px] h-px"
                  style={{ backgroundColor: "var(--border)" }}
                />
                {studioMenuItems.map((item, studioIndex) => (
                  <button
                    key={item.kind}
                    {...plusMenu.getItemProps(studioIndex + 5)}
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      plusMenu.closeWithFocusReturn();
                      handleQuickCreateStudio(item.kind, item.label);
                    }}
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span style={{ color: item.color }} aria-hidden="true">
                      {item.icon}
                    </span>
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
            )}
          </div>

          {!activeConversationId && (
            <div className="relative shrink-0" ref={projectMenuRef} onBlur={projectMenu.onWrapperBlur}>
              <button
                ref={projectTriggerRef}
                type="button"
                onClick={projectMenu.onTriggerClick}
                onKeyDown={projectMenu.onTriggerKeyDown}
                aria-label={selectedProject ? `Project: ${selectedProject.name}` : "Assign project"}
                title={selectedProject ? selectedProject.name : "Assign project"}
                aria-haspopup="menu"
                aria-expanded={projectMenuOpen}
                aria-controls={PROJECT_MENU_ID}
                className={`kt-btn-secondary flex h-[32px] items-center gap-[6px] text-[13px] leading-[18px] font-medium ${
                  projectIconOnly ? "w-[32px] justify-center px-0" : "max-w-[160px] px-[8px]"
                }`}
              >
                <Folder className="h-[15px] w-[15px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
                {!projectIconOnly && (
                  <>
                    <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
                      {selectedProject ? selectedProject.name : "Project"}
                    </span>
                    <ChevronDown
                      className="h-[14px] w-[14px] shrink-0"
                      strokeWidth={1.75}
                      style={{ color: "var(--muted)" }}
                      aria-hidden="true"
                    />
                  </>
                )}
              </button>

              {projectMenuOpen && (
                <div
                  id={PROJECT_MENU_ID}
                  role="menu"
                  aria-label="Assign project"
                  onKeyDown={projectMenu.onMenuKeyDown}
                  className={`absolute ${projectMenuPosClass} ${projectMenuHorizClass} z-40 w-[224px] max-w-[calc(100vw-16px)] rounded-[8px] p-[4px]`}
                  style={{
                    backgroundColor: "var(--surface-solid)",
                    border: "1px solid var(--border-strong)",
                    boxShadow: "var(--shadow-floating)",
                    left: projectMenuLeft === null ? undefined : projectMenuLeft,
                    maxHeight: projectMenuMaxHeight ?? undefined,
                    overflowY: projectMenuMaxHeight !== null ? "auto" : undefined,
                  }}
                >
                  <button
                    {...projectMenu.getItemProps(0)}
                    type="button"
                    role="menuitemradio"
                    aria-checked={selectedProjectId === null}
                    onClick={() => {
                      setSelectedProjectId(null);
                      projectMenu.closeWithFocusReturn();
                    }}
                    className={`kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] ${
                      selectedProjectId === null
                        ? "bg-[var(--accent-soft)] font-medium text-[var(--ink)]"
                        : "text-[var(--ink-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
                    }`}
                  >
                    <span>No project</span>
                    {selectedProjectId === null && (
                      <Check className="h-[14px] w-[14px] shrink-0" style={{ color: "var(--accent)" }} />
                    )}
                  </button>
                  {projects.length > 0 && (
                    <div
                      role="separator"
                      aria-orientation="horizontal"
                      className="my-[4px] h-px"
                      style={{ backgroundColor: "var(--border)" }}
                    />
                  )}
                  <div className="max-h-[200px] overflow-y-auto">
                    {projects.map((p, projectIndex) => {
                      const isSelected = p.id === selectedProjectId;
                      return (
                        <button
                          key={p.id}
                          {...projectMenu.getItemProps(projectIndex + 1)}
                          type="button"
                          role="menuitemradio"
                          aria-checked={isSelected}
                          onClick={() => {
                            setSelectedProjectId(p.id);
                            projectMenu.closeWithFocusReturn();
                          }}
                          className={`kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] ${
                            isSelected
                              ? "bg-[var(--accent-soft)] font-medium text-[var(--ink)]"
                              : "text-[var(--ink)] hover:bg-[var(--surface-hover)]"
                          }`}
                        >
                          <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
                            {p.name}
                          </span>
                          {isSelected && (
                            <Check className="h-[14px] w-[14px] shrink-0" style={{ color: "var(--accent)" }} />
                          )}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="flex min-w-0 shrink-0 items-center justify-end gap-[4px]">
          {showContextRing && <ContextRing />}
          <ComposerTpsPill />
          <MemoModelPickerPopover
            onOpenProviders={onOpenProviders}
            compact={compact}
            narrow={modelNarrow}
            placement={popoverPlacement}
          />

          {/* Animated 4-bar live waveform while dictating */}
          {dictating && (
            <div
              data-testid="dictation-waveform"
              aria-hidden="true"
              className="flex h-[32px] items-center gap-[2px] pr-[2px]"
            >
              {[0, 1, 2, 3].map((i) => {
                const h = Math.max(4, Math.min(18, 4 + voiceLevel * (10 + i * 2.5)));
                return (
                  <span
                    key={i}
                    className="w-[3px] rounded-full"
                    style={{
                      height: `${h}px`,
                      backgroundColor: "var(--presence)",
                      transition: "height 90ms linear",
                    }}
                  />
                );
              })}
            </div>
          )}

          <button
            type="button"
            onClick={() => void handleToggleDictation()}
            disabled={dictationStarting}
            aria-label={
              dictating
                ? "Stop voice dictation"
                : dictationStarting
                  ? "Starting voice dictation"
                  : "Voice input"
            }
            title={dictating ? "Stop dictation" : "Voice input"}
            aria-pressed={dictating}
            aria-busy={dictationStarting}
            data-testid="voice-input-btn"
            className="kt-btn-icon flex h-[32px] w-[32px] items-center justify-center"
            style={
              dictating
                ? { backgroundColor: "var(--presence-soft)", color: "var(--presence)" }
                : undefined
            }
          >
            <Mic className="h-4 w-4" strokeWidth={1.8} />
          </button>

          {isStreaming && activeConversationId ? (
            <div className="flex shrink-0 items-center gap-[4px]">
              {hasDraft && (
                <button
                  type="button"
                  onClick={() => void handleSubmit()}
                  aria-label="Send next"
                  title="Queue this follow-up to send when the current answer finishes"
                  data-testid="composer-send-next"
                  className="kt-btn-secondary flex h-[32px] items-center gap-[4px] px-[9px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                  style={{
                    backgroundColor: "var(--accent-soft)",
                    color: "var(--accent)",
                    border: "1px solid var(--border)",
                  }}
                >
                  <ArrowUp className="h-[13px] w-[13px]" strokeWidth={2.2} />
                  <span>Send next</span>
                </button>
              )}
              <button
                type="button"
                onClick={() => void cancelStream(activeConversationId)}
                aria-label="Stop generating"
                title="Stop generating"
                data-testid="composer-stop"
                className="kt-transition flex h-[32px] w-[32px] items-center justify-center rounded-[6px]"
                style={{
                  backgroundColor: "var(--danger-bg)",
                  color: "var(--danger)",
                }}
              >
                <Square className="h-[14px] w-[14px] fill-current" />
              </button>
            </div>
          ) : (
            <button
              type="button"
              disabled={!hasDraft}
              onClick={() => void handleSubmit()}
              aria-label="Send message"
              aria-describedby={activeOtherLocalChat ? "local-ai-busy-banner" : undefined}
              title="Send message"
              data-testid="composer-send"
              className="kt-btn-primary flex h-[32px] w-[32px] items-center justify-center"
            >
              <ArrowUp className="h-4 w-4" strokeWidth={2.2} />
            </button>
          )}
        </div>
      </div>
    </div>
  );

  // Subtle elevation: the composer reads as a raised sheet above the paper
  // background. The shadow lives on a wrapper rather than on
  // `.ap-composer-port`, because that class owns its own focus-within ring in
  // index.css and an inline shadow would override it.
  const composerShell = (
    <div
      data-testid="composer-shell"
      className="w-full rounded-[var(--radius-card,11px)]"
      style={{
        boxShadow:
          "0 1px 2px color-mix(in srgb, var(--ink) 7%, transparent), 0 20px 42px -28px color-mix(in srgb, var(--ink) 30%, transparent)",
      }}
    >
      {composerBlock}
    </div>
  );

  return (
    <main
      aria-label="Main workspace"
      data-testid="kotoba-main"
      className="relative flex min-w-0 flex-1 flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg)" }}
    >
      {/* No decorative backdrop layer: Wren is ink-on-paper, so the paper *is*
          the backdrop. This also removes a per-turn canvas/animation drain. */}

      {/* Soft readability scrim directly over the central column so text always pops */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 z-[1]"
        style={{ background: "var(--chat-scrim)" }}
      />

      {quickOpen && (
        <div className="absolute inset-x-0 top-0 z-50 mx-auto w-full max-w-[600px] px-[16px] pt-[64px]">
          <QuickAssistantPanel
            open={quickOpen}
            onClose={() => setQuickOpen(false)}
            onContinueInFullWorkspace={applyQuickHandoff}
            onSend={handleQuickSend}
            conversationId={activeConversationId}
            activeThreadId={activeConversationId}
            projectId={selectedProjectId ?? activeConversationForContext?.project_id ?? null}
            modelId={selectedModelId}
            isStreaming={isStreaming}
            deepResearch={deepResearch}
            planMode={planMode}
            responseText={quickResponseText}
            contextLabel={homeContextLabel}
            initialDraft={draft}
          />
        </div>
      )}

      <div className="relative z-10 flex min-h-0 flex-1 flex-col overflow-hidden">
        {error && (
          <div
            role="alert"
            className={`mx-auto mt-[12px] w-full max-w-[740px] ${compact ? "px-[16px]" : "px-[28px]"}`}
          >
            <div
              className="ap-glass rounded-[8px] p-[12px] text-[13px] leading-[18px]"
              style={{
                backgroundColor: "var(--danger-bg)",
                color: "var(--danger)",
                border: "1px solid var(--danger)",
              }}
            >
              Could not load workspace: {error}
            </div>
          </div>
        )}

        {activeSection !== "home" && !activeConversationId ? (
          <div className="min-h-0 flex-1 overflow-y-auto">
            <Suspense fallback={null}>
              <WorkspaceViews
                section={activeSection}
                onGoHome={() => onSelectSection("home")}
              />
            </Suspense>
          </div>
        ) : showThread ? (
          <>
            <Suspense fallback={<div className="min-h-0 flex-1" aria-hidden="true" />}>
              <ChatThread
                messages={activeMessages}
                compact={compact}
                onConnectProvider={onOpenProviders}
              />
            </Suspense>
            <div
              className={`mx-auto w-full max-w-[740px] shrink-0 ${showComposerWren ? "pt-[38px]" : "pt-[8px]"} ${
                compact ? "px-[14px] pb-[14px]" : "px-[28px] pb-[20px]"
              }`}
            >
              {composerShell}
            </div>
          </>
        ) : compact ? (
          /* Focused Companion Chat when a Studio or Browser is open on the right */
          <div className="flex min-h-0 flex-1 flex-col justify-between px-[16px] pb-[14px] pt-[20px]">
            <div className="my-auto flex flex-col gap-[12px]">
              <h2
                className="text-[16px] leading-[22px] font-semibold tracking-[-0.015em]"
                style={{ color: "var(--ink)" }}
              >
                Companion chat
              </h2>
              <p className="text-[13px] leading-[20px]" style={{ color: "var(--muted)" }}>
                Ask Kotoba to draft, revise, summarize, or cross-check the open studio.
              </p>
              <div className="mt-[4px] flex flex-col gap-[6px]">
                {[
                  "Tighten the structure and remove repetition",
                  "Summarize the key takeaways into bullets",
                  "Turn this into a 5-slide outline",
                ].map((prompt) => (
                  <button
                    key={prompt}
                    type="button"
                    onClick={() => void handleSubmit(prompt)}
                    className="ap-glass kt-transition flex min-h-[34px] items-center rounded-[8px] px-[10px] py-[6px] text-left text-[12.5px] leading-[18px] hover:border-[var(--border-strong)]"
                    style={{
                      color: "var(--ink-secondary)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    {prompt}
                  </button>
                ))}
              </div>
            </div>
            <div className={`shrink-0 ${showComposerWren ? "mt-[38px]" : "mt-[16px]"}`}>{composerShell}</div>
          </div>
        ) : activeConversationId && messagesError ? (
          /* The transcript failed to load. Saying so (with a retry) is the
             difference between "this chat is broken" and the old behaviour:
             dropping into the Home greeting, which reads as an empty chat and
             invites sending into an invisible history. */
          <div
            data-testid="home-thread-load-error"
            role="alert"
            className={`mx-auto flex min-h-0 w-full max-w-[740px] flex-1 flex-col justify-center gap-[12px] ${
              compact ? "px-[16px]" : "px-[28px]"
            }`}
          >
            <div
              className="ap-glass rounded-[8px] p-[14px] text-[13px] leading-[19px]"
              style={{
                backgroundColor: "var(--danger-bg)",
                color: "var(--danger)",
                border: "1px solid var(--danger)",
              }}
            >
              <p className="font-medium">Could not load this conversation.</p>
              <p className="mt-[4px] break-words opacity-90">{messagesError}</p>
            </div>
            <div className="flex flex-wrap items-center gap-[8px]">
              <button
                type="button"
                onClick={retryLoadMessages}
                data-testid="home-thread-retry"
                className="kt-btn-primary flex h-[28px] items-center px-[10px] text-[12px] leading-[16px] font-semibold"
              >
                Try again
              </button>
              <span className="text-[12px] leading-[17px]" style={{ color: "var(--muted)" }}>
                Your messages are still stored locally.
              </span>
            </div>
          </div>
        ) : activeConversationId && messagesLoading ? (
          /* A chat is open but its transcript has not landed yet: a calm
             paper skeleton, never the Home greeting (which reads as empty). */
          <div
            data-testid="home-thread-skeleton"
            role="status"
            aria-busy="true"
            aria-live="polite"
            className={`mx-auto flex min-h-0 w-full max-w-[740px] flex-1 flex-col gap-[14px] pt-[40px] ${
              compact ? "px-[16px]" : "px-[28px]"
            }`}
          >
            <span className="sr-only">Loading this conversation…</span>
            {[68, 92, 54].map((width, i) => (
              <div
                key={i}
                className="h-[13px] rounded-[4px]"
                style={{
                  width: `${width}%`,
                  backgroundColor: "var(--surface-2)",
                  border: "1px solid var(--border)",
                  opacity: 1 - i * 0.18,
                }}
                aria-hidden="true"
              />
            ))}
          </div>
        ) : (
          /* Wren Home Desk — warm ivory paper, cobalt ink, zero chrome */
          <div className="min-h-0 flex-1 overflow-y-auto">
            <div className="mx-auto flex w-full max-w-[740px] flex-col px-[28px] pb-[44px] pt-[64px]">
              <h1
                className="inline-flex items-baseline gap-[5px] text-[34px] leading-[40px] font-semibold tracking-[-0.025em]"
                style={{ color: "var(--ink)" }}
              >
                <span>{activeTheme.identity?.homeGreeting ?? "What can I help with?"}</span>
              </h1>

              {/* B04: one calm context line + a single row of intent chips
                  replaces the repeated studio choices. Studios stay on the
                  binder rail and in the composer + menu. */}
              <div className="mt-[14px] flex flex-wrap items-center gap-[8px]">
                <span
                  data-testid="home-context-line"
                  className="min-w-0 truncate text-[12.5px] leading-[17px]"
                  style={{ color: "var(--muted)" }}
                >
                  {homeContextLabel}
                </span>
                <span className="flex-1" aria-hidden="true" />
                <button
                  type="button"
                  data-testid="home-open-quick"
                  aria-label="Open quick assistant"
                  title="Quick assistant — capture, ask, or continue in the full workspace"
                  onClick={() => setQuickOpen(true)}
                  className="kt-btn-secondary flex h-[28px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium"
                >
                  <Sparkles
                    className="h-[13px] w-[13px]"
                    strokeWidth={1.8}
                    style={{ color: "var(--accent)" }}
                    aria-hidden="true"
                  />
                  <span>Quick assistant</span>
                </button>
                <button
                  type="button"
                  onClick={handleOpenPdf}
                  title="Open a PDF and ask about it"
                  data-testid="home-open-pdf"
                  className="kt-btn-secondary flex h-[28px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium"
                >
                  <FileType2
                    className="h-[14px] w-[14px]"
                    strokeWidth={1.8}
                    style={{ color: "var(--studio-doc)" }}
                    aria-hidden="true"
                  />
                  <span>PDF</span>
                </button>
              </div>

              <div
                role="group"
                aria-label="Start with"
                data-testid="home-intent-chips"
                className={`mt-[10px] flex flex-wrap items-center gap-[6px] ${showComposerWren ? "mb-[38px]" : "mb-[12px]"}`}
              >
                {rankedHomeIntents.map((intent) => (
                  <button
                    key={intent.id}
                    type="button"
                    data-testid="home-intent-chip"
                    data-intent={intent.id}
                    aria-pressed={selectedIntentId === intent.id}
                    aria-label={`${intent.label}: ${intent.hint}`}
                    title={intent.hint}
                    onClick={() => applyHomeIntent(intent)}
                    className="kt-btn-secondary flex h-[28px] items-center rounded-full px-[11px] text-[12.5px] leading-[16px] font-medium"
                    style={
                      selectedIntentId === intent.id
                        ? { backgroundColor: "var(--accent-soft)", color: "var(--ink)" }
                        : undefined
                    }
                  >
                    {intent.label}
                  </button>
                ))}
              </div>

              {quickFileNotice && (
                <p
                  data-testid="home-quick-file-notice"
                  className="mb-[12px] text-[12px] leading-[17px]"
                  style={{ color: "var(--muted)" }}
                >
                  {quickFileNotice}
                </p>
              )}


              {composerShell}

              {/* B04: unfinished work (saved drafts, live threads) sits
                  ahead of the artifact folios — never placeholder items. */}
              {unfinishedItems.length > 0 && (
                <section
                  aria-label="Unfinished work"
                  data-testid="home-unfinished-work"
                  className="relative z-10 mt-[24px] w-full"
                >
                  <h2
                    className="text-[12px] leading-[18px] font-medium"
                    style={{ color: "var(--ink-secondary)" }}
                  >
                    Unfinished work
                  </h2>
                  <div className="mt-[8px] flex flex-col gap-[6px]">
                    {unfinishedItems.map(({ conversation, hasDraft, isStreaming: convStreaming }) => (
                      <button
                        key={conversation.id}
                        type="button"
                        data-testid="home-unfinished-item"
                        onClick={() => setActiveConversation(conversation.id)}
                        className="kt-transition flex min-h-[34px] w-full items-center justify-between gap-[8px] rounded-[8px] px-[12px] py-[6px] text-left hover:border-[var(--border-strong)]"
                        style={{
                          border: "1px solid var(--border)",
                          color: "var(--ink)",
                          backgroundColor: "var(--surface-solid)",
                        }}
                      >
                        <span className="min-w-0 truncate text-[13px] leading-[18px] font-medium">
                          {conversation.title?.trim() ? conversation.title : "Untitled"}
                        </span>
                        <span
                          className="flex shrink-0 items-center gap-[6px] text-[11.5px] leading-[16px]"
                          style={{ color: "var(--muted)" }}
                        >
                          {convStreaming && <span>Answering…</span>}
                          {hasDraft && (
                            <span data-testid="home-unfinished-draft-badge">Draft saved</span>
                          )}
                          <span>{conversation.updated_at?.slice(0, 10)}</span>
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
              )}

              {/* Real-Content Artifact Folios */}
              {showArtifactsRow && (
                <section aria-label="Jump back in" className="relative z-10 mt-[32px] w-full">
                  <div className="mb-[10px] flex h-[28px] items-center justify-between">
                    <h2
                      className="text-[12px] leading-[18px] font-medium"
                      style={{ color: "var(--ink-secondary)" }}
                    >
                      Jump back in
                    </h2>

                    <button
                      type="button"
                      onClick={() => onSelectSection("artifacts")}
                      className="kt-btn-secondary flex h-[28px] items-center px-[8px] text-[12px] leading-[16px] font-medium"
                    >
                      View all
                    </button>
                  </div>

                  <div className={`grid gap-[12px] ${artifactGridCols}`}>
                    {recentArtifacts.map((artifact) => (
                      <MemoArtifactPreviewCard
                        key={artifact.id}
                        artifact={artifact}
                        onOpen={openArtifact}
                      />
                    ))}
                  </div>
                </section>
              )}
            </div>
          </div>
        )}
      </div>
    </main>
  );
};
