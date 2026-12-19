import { create } from "zustand";
import {
  addArtifactComment,
  addProvider,
  browserHide as hideBrowserWebview,
  bulkSetModelsEnabled,
  cancelChatStream,
  createArtifact,
  createConversation,
  deleteArtifact,
  deleteArtifactComment,
  deleteConversation,
  deleteProvider,
  deleteProject,
  detectLocalProviders,
  duplicateArtifact,
  exportAndOpenArtifact,
  exportArtifact,
  getAppBootstrap,
  getSettings,
  listArtifactComments,
  listArtifactVersions,
  listArtifacts,
  listConversations,
  listMessages,
  listProjects,
  listProviders,
  onAgentUi,
  onChatStream,
  onDocStream,
  type AgentUiEvent,
  resolveArtifactComment,
  restoreArtifactVersion,
  sendChatMessage,
  setModelEnabled,
  streamDocDraft,
  updateArtifact,
  validateAndSyncModels,
  createProject,
  setSetting,
  updateConversation,
  listMemories as ipcListMemories,
  addMemory as ipcAddMemory,
  updateMemory as ipcUpdateMemory,
  deleteMemory as ipcDeleteMemory,
  listMcpServers as ipcListMcpServers,
  upsertMcpServer as ipcUpsertMcpServer,
  setMcpServerEnabled as ipcSetMcpServerEnabled,
  deleteMcpServer as ipcDeleteMcpServer,
  probeMcpServer as ipcProbeMcpServer,
  probeMcpServerById as ipcProbeMcpServerById,
  listScheduledTasks as ipcListScheduledTasks,
  createScheduledTask as ipcCreateScheduledTask,
  setScheduledTaskEnabled as ipcSetScheduledTaskEnabled,
  deleteScheduledTask as ipcDeleteScheduledTask,
  runScheduledTaskNow as ipcRunScheduledTaskNow,
  attachFileBytes as ipcAttachFileBytes,
  listAttachments as ipcListAttachments,
  deleteAttachment as ipcDeleteAttachment,
  onSchedulerTaskDue,
  updateProvider as ipcUpdateProvider,
  addManualModel as ipcAddManualModel,
  truncateMessagesFrom as ipcTruncateMessagesFrom,
  forkConversationFrom as ipcForkConversationFrom,
  listSkills as ipcListSkills,
  createSkill as ipcCreateSkill,
  updateSkill as ipcUpdateSkill,
  deleteSkill as ipcDeleteSkill,
  getUsageSummary as ipcGetUsageSummary,
  setProjectMountMode as ipcSetProjectMountMode,
  pickLocalPdf as ipcPickLocalPdf,
  readLocalPdf as ipcReadLocalPdf,
  checkForUpdate as ipcCheckForUpdate,
  installUpdate as ipcInstallUpdate,
  onUpdateProgress as ipcOnUpdateProgress,
  openExternalUrl,
  onHumanHelpNeeded,
  resolveHumanHelp as ipcResolveHumanHelp,
  type Attachment,
  type SchedulerTaskDueEvent,
} from "./ipc";
import { compactConversation as ipcCompactConversation } from "./ipc/chat";
import { invoke as tauriInvoke, isTauri } from "./ipc/core";
import { resetBrowserSession as ipcResetBrowserSession } from "./ipc/workspace";
import type {
  Artifact,
  ArtifactComment,
  ArtifactVersion,
  Bootstrap,
  BrowserTab,
  ColorMode,
  ContextUsageState,
  Conversation,
  CreateArtifactInput,
  CreateConversationInput,
  CreateProjectInput,
  CreateScheduledTaskInput,
  DocOutlineSection,
  DocStreamEvent,
  Effort,
  ExportResult,
  LocalProviderProbe,
  McpHealth,
  McpServer,
  MemoryItem,
  Message,
  Model,
  PreviewMode,
  Project,
  Provider,
  ScheduledTask,
  StreamEvent,
  Theme,
  UpdateArtifactInput,
  UpdateConversationPatch,
  UpsertMcpServerInput,
  Skill,
  UsageSummary,
  CreateSkillInput,
  UpdateSkillInput,
  MountMode,
  HumanHelpRequest,
  UpdateInfo,
} from "./types";
import type { ThemeExtensionManifest } from "../theme/themeSchema";
import { parseCustomThemesJson } from "../theme/themeEngine";
import {
  claimNextFollowUp,
  clearConversationFollowUps,
  enqueueFollowUp as enqueueFollowUpPure,
  pauseQueuedFollowUps,
  removeFollowUp as removeFollowUpPure,
  requeuePausedFollowUp,
  type QueuedFollowUp,
  type QueuedFollowUpMap,
} from "./queuedFollowUps";
import {
  createStreamTurn,
  inferStreamPhase,
  isCancellationError,
  isTerminalPhase,
  reduceStreamEvent,
  turnToViewState,
  viewToTurnState,
  type StreamPhase,
  type StreamToolCall,
  type StreamTurnState,
  type StreamViewState,
} from "./streamReducer";

/** Canonical theme id. Every other historical id (`apsis`, `sumi`, ...) aliases here. */
export const DEFAULT_THEME_ID = "wren";

interface KotobaState {
  bootstrap: Bootstrap | null;
  loading: boolean;
  error: string | null;

  theme: Theme;
  customThemes: ThemeExtensionManifest[];
  colorMode: ColorMode;
  previewMode: PreviewMode;
  sidebarOpen: boolean;
  activeConversationId: string | null;

  conversations: Conversation[];
  projects: Project[];
  artifacts: Artifact[];

  // M1: providers / chat
  providers: Provider[];
  models: Model[];
  messagesByConversation: Record<string, Message[]>;
  messageSnapshotsByConversation: Record<string, MessageSnapshot[]>;
  streamingByConversation: Record<string, StreamingState>;
  queuedFollowUpsByConversation: QueuedFollowUpMap;
  attachmentsByConversation: Record<string, Attachment[]>;
  contextUsageByConv: Record<string, ContextUsageState>;
  selectedModelId: string | null;
  /* Persisted default model (settings key `defaultModelId`). */
  defaultModelId: string | null;
  selectedEffort: Effort;
  localProbe: LocalProviderProbe | null;

  // M2: split-pane + docs studio
  openArtifactId: string | null;
  splitRatio: number;
  lastRightPane: { type: "artifact"; id: string } | { type: "browser" } | null;
  agentActivity: {
    active: boolean;
    label: string;
    targetKind: "doc" | "slides" | "sheet" | "design" | "whiteboard" | "browser" | null;
  };

  // M4: watchable in-app live browser (BrowserPane)
  browserOpen: boolean;
  browserTabs: BrowserTab[];
  browserActiveTabId: string;
  browserAiStatus: string | null;
  artifactComments: Record<string, ArtifactComment[]>;
  artifactVersions: Record<string, ArtifactVersion[]>;
  docStream: DocStreamState | null;
  lastExport: ExportResult | null;

  // M5/M6: editable memory, MCP plugin hub, scheduled tasks
  memories: MemoryItem[];
  mcpServers: McpServer[];
  mcpHealthById: Record<string, McpHealth>;
  scheduledTasks: ScheduledTask[];

  // In-app PDF studio (right pane)
  openPdf: {
    path: string;
    name: string;
    base64: string;
    textPreview: string;
    byteLen: number;
  } | null;
  pdfOpen: boolean;

  // Skills + token usage (frontend-workflows)
  skills: Skill[];
  usageSummary: UsageSummary | null;

  // Tokens-per-second readout (optional, off by default)
  showTps: boolean;
  liveTps: number | null;
  lastTps: number | null;
  showComposerWren: boolean;

  // Live-browser human-help handoff (`agent://human_help_needed`)
  pendingHumanHelp: HumanHelpRequest | null;

  // Stable in-app updater
  updateInfo: UpdateInfo | null;
  updateDismissed: boolean;
  agentStatus: string | null;
  checkingUpdate: boolean;
  installingUpdate: boolean;
  updateStatus: string | null;

  loadBootstrap: () => Promise<void>;
  refreshConversations: () => Promise<void>;
  refreshProjects: () => Promise<void>;
  refreshArtifacts: () => Promise<void>;
  refreshSettings: () => Promise<void>;
  refreshProviders: () => Promise<void>;

  setTheme: (theme: Theme) => Promise<void>;
  installCustomTheme: (manifest: ThemeExtensionManifest) => Promise<void>;
  removeCustomTheme: (themeId: string) => Promise<void>;
  setColorMode: (mode: ColorMode) => Promise<void>;
  /** Batched theme + mode switch: one state update, one coalesced persist. */
  setThemeAndMode: (theme: Theme, mode?: ColorMode) => Promise<void>;
  setPreviewMode: (mode: PreviewMode) => Promise<void>;
  setShowComposerWren: (show: boolean) => void;
  setSidebarOpen: (open: boolean) => void;
  toggleSidebar: () => void;
  setActiveConversation: (id: string | null) => void;

  newConversation: (input?: CreateConversationInput) => Promise<Conversation>;
  patchConversation: (id: string, patch: UpdateConversationPatch) => Promise<void>;
  removeConversation: (id: string) => Promise<void>;
  newProject: (input: CreateProjectInput) => Promise<Project>;
  removeProject: (id: string) => Promise<void>;
  setProjectMountMode: (projectId: string, mountMode: MountMode) => Promise<Project>;

  probeLocalProviders: () => Promise<void>;
  addProvider: (input: { name: string; kind: string; base_url?: string | null; api_key?: string | null }) => Promise<Provider>;
  editProvider: (input: { id: string; name: string; base_url?: string | null; api_key?: string | null }) => Promise<Provider>;
  removeProvider: (id: string) => Promise<void>;
  syncProviderModels: (providerId: string) => Promise<void>;
  addCustomModel: (providerId: string, modelId: string, displayName: string) => Promise<Model>;
  toggleModel: (modelId: string, enabled: boolean) => Promise<void>;
  bulkToggleModels: (providerId: string, mode: "all" | "none" | "recommended") => Promise<void>;
  loadMessages: (conversationId: string) => Promise<void>;
  sendMessage: (conversationId: string, content: string) => Promise<void>;
  editAndResendMessage: (conversationId: string, messageId: string, newContent: string) => Promise<void>;
  regenerateFromMessage: (conversationId: string, assistantMessageId: string) => Promise<void>;
  forkAtMessage: (conversationId: string, upToMessageId: string) => Promise<Conversation>;
  loadMessageSnapshots: (conversationId: string) => Promise<void>;
  restoreMessageSnapshot: (conversationId: string, snapshotId: string) => Promise<void>;
  cancelStream: (conversationId: string) => Promise<void>;
  enqueueFollowUp: (
    conversationId: string,
    input: { rawText: string; text?: string; deepResearch?: boolean; planMode?: boolean },
  ) => QueuedFollowUp | null;
  removeQueuedFollowUp: (conversationId: string, followUpId?: string) => QueuedFollowUp | null;
  stopAndSendFollowUp: (conversationId: string, followUpId?: string) => Promise<void>;
  retryQueuedFollowUp: (conversationId: string, followUpId?: string) => Promise<void>;
  compactConversation: (conversationId: string) => Promise<ContextUsageState>;
  setSelectedModel: (modelId: string | null) => void;
  setDefaultModel: (modelId: string | null) => Promise<void>;
  setSelectedEffort: (effort: Effort) => void;

  // File attachments (#1)
  attachFile: (
    conversationId: string,
    filename: string,
    mimeType: string,
    base64Data: string,
  ) => Promise<Attachment>;
  loadAttachments: (conversationId: string) => Promise<Attachment[]>;
  removeAttachment: (id: string, conversationId?: string) => Promise<void>;

  // M2 actions
  openArtifact: (id: string | null) => void;
  reopenRightPane: () => void;
  openPdfFile: () => Promise<void>;
  openPdfPane: () => void;
  closePdfPane: () => void;

  // M4 actions (browser pane state; BrowserPane syncs the native child
  // WebView via ipc browserOpen/browserSetBounds/browserNavigate)
  openBrowserPane: (url?: string) => void;
  closeBrowserPane: () => void;
  navigateBrowserTab: (url: string) => void;
  addBrowserTab: (url?: string) => void;
  closeBrowserTab: (id: string) => void;
  setActiveBrowserTab: (id: string) => void;
  setBrowserAiStatus: (status: string | null) => void;
  closeArtifact: () => void;
  setSplitRatio: (ratio: number) => void;
  createNewArtifact: (input: CreateArtifactInput) => Promise<Artifact>;
  saveArtifact: (id: string, patch: UpdateArtifactInput) => Promise<Artifact>;
  cloneArtifact: (id: string) => Promise<Artifact>;
  removeArtifact: (id: string) => Promise<void>;
  loadArtifactVersions: (artifactId: string) => Promise<void>;
  restoreVersion: (artifactId: string, versionId: string) => Promise<Artifact>;
  loadArtifactComments: (artifactId: string) => Promise<void>;
  createComment: (artifactId: string, anchorText: string, body: string, author?: string | null) => Promise<ArtifactComment>;
  toggleCommentResolved: (commentId: string, resolved: boolean) => Promise<void>;
  removeComment: (commentId: string) => Promise<void>;
  exportCurrentArtifact: (format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf", outputPath?: string | null) => Promise<ExportResult | null>;
  exportAndOpenCurrentArtifact: (format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf") => Promise<ExportResult | null>;
  startDocDraftStream: (artifactId: string, prompt: string) => Promise<void>;

  // M5/M6 actions
  refreshMemories: () => Promise<void>;
  loadMemories: () => Promise<void>;
  addMemory: (content: string, category?: string | null) => Promise<MemoryItem>;
  createMemory: (content: string, category?: string | null) => Promise<MemoryItem>;
  updateMemory: (id: string, content: string, category?: string | null) => Promise<MemoryItem>;
  deleteMemory: (id: string) => Promise<void>;
  removeMemory: (id: string) => Promise<void>;

  refreshMcpServers: () => Promise<void>;
  loadMcpServers: () => Promise<void>;
  upsertMcpServer: (input: UpsertMcpServerInput) => Promise<McpServer>;
  saveMcpServer: (input: UpsertMcpServerInput) => Promise<McpServer>;
  setMcpServerEnabled: (id: string, enabled: boolean) => Promise<McpServer>;
  toggleMcpServer: (id: string, enabled: boolean) => Promise<McpServer>;
  deleteMcpServer: (id: string) => Promise<void>;
  removeMcpServer: (id: string) => Promise<void>;
  probeMcpServer: (command: string) => Promise<McpHealth>;
  probeMcpServerById: (id: string) => Promise<McpHealth>;

  refreshScheduledTasks: () => Promise<void>;
  loadScheduledTasks: () => Promise<void>;
  createScheduledTask: (input: CreateScheduledTaskInput) => Promise<ScheduledTask>;
  setScheduledTaskEnabled: (id: string, enabled: boolean) => Promise<ScheduledTask>;
  toggleScheduledTask: (id: string, enabled: boolean) => Promise<ScheduledTask>;
  deleteScheduledTask: (id: string) => Promise<void>;
  removeScheduledTask: (id: string) => Promise<void>;
  runScheduledTaskNow: (id: string) => Promise<Conversation>;
  runTaskNow: (id: string) => Promise<Conversation>;

  // Skills + usage
  refreshSkills: () => Promise<void>;
  loadSkills: () => Promise<void>;
  createSkill: (input: CreateSkillInput) => Promise<Skill>;
  addSkill: (input: CreateSkillInput) => Promise<Skill>;
  updateSkill: (input: UpdateSkillInput) => Promise<Skill>;
  deleteSkill: (id: string) => Promise<void>;
  removeSkill: (id: string) => Promise<void>;
  setSkillEnabled: (id: string, enabled: boolean) => Promise<Skill>;
  toggleSkill: (id: string, enabled: boolean) => Promise<Skill>;
  refreshUsageSummary: (conversationId?: string | null) => Promise<void>;
  loadUsageSummary: (conversationId?: string | null) => Promise<void>;

  // Tokens-per-second toggle (persisted as `show_tps`)
  setShowTps: (v: boolean) => Promise<void>;

  // Human-help handoff
  resolvePendingHumanHelp: (resumed: boolean, note?: string) => Promise<void>;

  // Stable updater
  checkForUpdates: () => Promise<void>;
  installAvailableUpdate: () => Promise<void>;
  dismissUpdate: () => void;
}

export interface DocStreamState {
  artifactId: string;
  activeSectionId: string | null;
  activeHeading: string | null;
  isStreaming: boolean;
  sections: DocOutlineSection[];
  streamedTextBySection: Record<string, string>;
  error: string | null;
}

export type ToolCallRecord = StreamToolCall;

/**
 * Per-conversation streaming state as rendered by the UI. `phase` is the
 * authoritative lifecycle value (terminal phases are absorbing — see
 * `src/lib/streamReducer.ts`); the legacy booleans are projections of it so
 * existing consumers keep working unchanged.
 */
export interface StreamingState extends StreamViewState {
  phase?: StreamPhase;
}

/**
 * A05: a recoverable snapshot of one conversation tail, captured by the
 * backend in the same transaction that truncates it for a regeneration or
 * edit (or kept in-memory in the browser fallback). `payload_json` parses
 * to the original `Message[]` starting at `anchor_offset`, so previous/
 * next version switching can restore the original answer AND every
 * subsequent turn.
 */
export interface MessageSnapshot {
  id: string;
  conversation_id: string;
  anchor_message_id: string;
  anchor_offset: number;
  payload_json: string;
  created_at: string;
}

// ---------------------------------------------------------------------------
// Built-in Local AI: one chat at a time
//
// Local AI answers a single conversation at a time on the GPU, so the UI needs
// to know when *another* chat currently holds that turn. Everything below is
// pure and derived from state, so the banner can never disagree with the
// stream indicators.
// ---------------------------------------------------------------------------

/** Provider kind used by the built-in, on-device Local AI (see src-tauri). */
const LOCAL_AI_PROVIDER_KIND = "local_ai";

/** Calm fallback used when the backend sends no human sentence of its own. */
export const LOCAL_AI_BUSY_FALLBACK =
  "Local AI is finishing another chat — it answers one chat at a time on your PC. Wait a moment or stop the other chat first.";

export interface OtherLocalAiChat {
  id: string;
  title: string;
}

export interface OtherLocalAiChatInput {
  activeConversationId: string | null;
  streamingByConversation: Record<string, StreamingState>;
  conversations: Conversation[];
  models: Model[];
  providers: Provider[];
  selectedModelId: string | null;
}

/**
 * Find the other conversation currently holding Local AI's single turn.
 *
 * A conversation counts as Local AI when the selected model belongs to a
 * `local_ai` provider (the usual case, since the picker is global) or when the
 * conversation itself recorded a Local AI model before the user switched
 * models mid-stream. Returns null when nothing else is streaming, when no
 * Local AI provider exists, or when the only running chat is the active one.
 */
export function selectOtherLocalAiChat(
  state: OtherLocalAiChatInput,
): OtherLocalAiChat | null {
  const localProviderIds = new Set(
    state.providers
      .filter((p) => (p.kind ?? "").toLowerCase() === LOCAL_AI_PROVIDER_KIND)
      .map((p) => p.id),
  );
  if (localProviderIds.size === 0) return null;

  const localModels = state.models.filter((m) => localProviderIds.has(m.provider_id));
  const localModelIds = new Set(localModels.map((m) => m.id.toLowerCase()));
  const localModelKeys = new Set(
    localModels.flatMap((m) => [m.id.toLowerCase(), m.model_id.toLowerCase()]),
  );

  const others = Object.keys(state.streamingByConversation).filter(
    (id) =>
      id !== state.activeConversationId &&
      Boolean(state.streamingByConversation[id]?.isStreaming),
  );
  if (others.length === 0) return null;

  // A conversation that recorded a Local AI model is definitive; otherwise
  // fall back to the global selection (the model the next turn would use).
  const explicitlyLocal = others.find((id) => {
    const recorded = state.conversations.find((c) => c.id === id)?.model_id;
    if (!recorded) return false;
    const key = recorded.toLowerCase();
    return localModelKeys.has(key) || localModelIds.has(key);
  });
  const selected = state.models.find((m) => m.id === state.selectedModelId);
  const selectedIsLocal = selected ? localProviderIds.has(selected.provider_id) : false;
  const busyId = explicitlyLocal ?? (selectedIsLocal ? others[0] : undefined);
  if (!busyId) return null;

  const title = state.conversations.find((c) => c.id === busyId)?.title?.trim();
  return { id: busyId, title: title || "another chat" };
}

/**
 * The backend rejects a second concurrent Local AI turn with
 * `LOCAL_AI_BUSY:<conversation_id>:<human message>`. Split that apart so the
 * UI can show the sentence and never leak the machine prefix.
 *
 * Only a string whose *prefix* is exactly the marker is machine data. A
 * provider that merely echoes the token somewhere inside its own error prose
 * must pass through byte-identical, so we never transform unrelated failures
 * into a "Local AI is busy" banner (audit finding L4).
 */
export function parseLocalAiBusyError(
  raw: string,
): { conversationId: string | null; message: string } | null {
  const MARKER = "LOCAL_AI_BUSY:";
  const text = (raw ?? "").trim();
  if (!text.startsWith(MARKER)) return null;
  let rest = text.slice(MARKER.length).trim();
  let conversationId: string | null = null;
  const splitAt = rest.indexOf(":");
  if (splitAt > 0) {
    const candidate = rest.slice(0, splitAt).trim();
    const tail = rest.slice(splitAt + 1).trim();
    // The id is a bare token; anything with spaces is already the sentence.
    if (candidate && !/\s/.test(candidate)) {
      conversationId = candidate;
      rest = tail;
    }
  }
  const message = rest.trim();
  // Never hand the machine marker back to a person, whatever the tail holds.
  if (!message || message.includes("LOCAL_AI_BUSY")) {
    return { conversationId, message: LOCAL_AI_BUSY_FALLBACK };
  }
  return { conversationId, message };
}

/**
 * Normalise an error for display. Local AI's one-chat guard arrives with a
 * `LOCAL_AI_BUSY:` machine prefix; every other error is passed through
 * unchanged so existing provider/JSON formatting in ChatThread keeps working.
 */
export function friendlyChatError(raw: string): string {
  const busy = parseLocalAiBusyError(raw);
  return busy ? busy.message : raw;
}

/**
 * Legacy theme ids → the single built-in Wren theme. Persisted settings from
 * older installs must never leave the app on a theme that no longer exists.
 */
const LEGACY_THEME_ALIASES: Record<string, string> = {
  apsis: DEFAULT_THEME_ID,
  sumi: DEFAULT_THEME_ID,
  pc98: DEFAULT_THEME_ID,
  quiet: DEFAULT_THEME_ID,
  muse: DEFAULT_THEME_ID,
  mistral: DEFAULT_THEME_ID,
  corporate: DEFAULT_THEME_ID,
  aurora: DEFAULT_THEME_ID,
};

function asTheme(value: string | undefined): Theme {
  const id = (value ?? "").trim();
  if (!id) return DEFAULT_THEME_ID;
  return LEGACY_THEME_ALIASES[id] ?? id;
}

/** Light is the established default; only an explicit `dark` opts out. */
function asColorMode(value: string | undefined): ColorMode {
  return (value ?? "").trim().toLowerCase() === "dark" ? "dark" : "light";
}

function asPreviewMode(value: string | undefined): PreviewMode | null {
  const v = (value ?? "").trim();
  if (v === "themed") return "themed";
  // `true_paper` is the persisted token for the true-export (light print
  // paper) preview; accept the `true-export` spelling as an alias.
  if (v === "true_paper" || v === "true-export") return "true_paper";
  return null;
}

/**
 * Studio preview default when the user has never saved a preference:
 * `themed` (dark sheet) in dark mode, `true_paper` (true-export light
 * paper) in light mode. Explicit toggles always win (see
 * `previewModeExplicit`).
 */
function defaultPreviewMode(colorMode: ColorMode): PreviewMode {
  return colorMode === "dark" ? "themed" : "true_paper";
}

/** True once the user has explicitly saved a preview preference. */
let previewModeExplicit = false;

/** Local-storage mirror key for the explicit preview preference. */
const PREVIEW_MODE_STORAGE_KEY = "kotoba:previewMode";

function readStoredPreviewModePreference(): PreviewMode | null {
  try {
    if (typeof window === "undefined") return null;
    return asPreviewMode(window.localStorage.getItem(PREVIEW_MODE_STORAGE_KEY) ?? undefined);
  } catch {
    return null;
  }
}

function storePreviewModePreference(mode: PreviewMode): void {
  try {
    if (typeof window === "undefined") return;
    window.localStorage.setItem(PREVIEW_MODE_STORAGE_KEY, mode);
  } catch {
    // Storage unavailable — the backend setting below still persists it.
  }
}

function resolvePreviewMode(
  saved: string | undefined,
  colorMode: ColorMode,
  current: PreviewMode,
): PreviewMode {
  const parsed = asPreviewMode(saved);
  if (parsed) {
    previewModeExplicit = true;
    return parsed;
  }
  const stored = readStoredPreviewModePreference();
  if (stored) {
    previewModeExplicit = true;
    return stored;
  }
  return previewModeExplicit ? current : defaultPreviewMode(colorMode);
}

const DEFAULT_BROWSER_URL = "about:blank";

/**
 * Keep the selected model usable: when the current selection is disabled or
 * no longer exists (provider sync, model toggle, bulk disable), fall back to
 * the first enabled model so the composer never points at a dead model.
 */
function reconcileSelectedModel(
  models: Model[],
  selectedModelId: string | null,
): string | null {
  if (selectedModelId && models.some((m) => m.id === selectedModelId && m.enabled)) {
    return selectedModelId;
  }
  return models.find((m) => m.enabled)?.id ?? null;
}

function newBrowserTabId(): string {
  return `tab-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

function browserTabTitle(url: string): string {
  try {
    const parsed = new URL(url);
    return parsed.hostname || url;
  } catch {
    return url || "New tab";
  }
}

/**
 * Fire-and-forget, coalescing settings persistence. UI state is updated
 * synchronously by callers; the IPC write happens off the critical path and
 * rapid repeated writes to the same key collapse into one round-trip.
 */
const pendingSettingWrites = new Map<string, string>();
let settingFlushScheduled = false;
function persistSetting(key: string, value: string): void {
  pendingSettingWrites.set(key, value);
  if (settingFlushScheduled) return;
  settingFlushScheduled = true;
  queueMicrotask(() => {
    settingFlushScheduled = false;
    const entries = [...pendingSettingWrites];
    pendingSettingWrites.clear();
    for (const [k, v] of entries) {
      setSetting(k, v).catch((err) => console.warn(`[settings] failed to persist ${k}`, err));
    }
  });
}

/**
 * Right-pane patch for starting on a (new) conversation: every chat starts
 * clean. The open artifact survives only when it already belongs to the
 * conversation being opened; PDF/browser/last-pane memory are always
 * cleared so another chat's studio can never be hijacked.
 */
function cleanChatStartPatch(
  s: Pick<KotobaState, "openArtifactId" | "artifacts">,
  nextConversationId: string | null,
): Pick<
  KotobaState,
  "openArtifactId" | "pdfOpen" | "browserOpen" | "browserTabs" | "browserActiveTabId" | "lastRightPane"
> {
  const open = s.openArtifactId ? s.artifacts.find((a) => a.id === s.openArtifactId) : null;
  const keepOpen = Boolean(open && nextConversationId && open.conversation_id === nextConversationId);
  return {
    openArtifactId: keepOpen ? s.openArtifactId : null,
    pdfOpen: false,
    browserOpen: false,
    browserTabs: [],
    browserActiveTabId: "",
    lastRightPane: null,
  };
}

let pendingBrowserReset: Promise<void> = Promise.resolve();

/** Await any in-flight browser session reset before opening a new WebView. */
export function waitForBrowserReset(): Promise<void> {
  return pendingBrowserReset;
}

/** Best-effort serialized browser-session reset (never throws to the caller). */
function resetBrowserSessionBestEffort(): void {
  pendingBrowserReset = pendingBrowserReset
    .catch(() => {})
    .then(() => ipcResetBrowserSession())
    .then(() => undefined)
    .catch(() => {});
}

function makeBrowserTab(url: string): BrowserTab {
  return { id: newBrowserTabId(), title: browserTabTitle(url), url };
}

export const useKotobaStore = create<KotobaState>((set, get) => ({
  bootstrap: null,
  loading: false,
  error: null,

  theme: DEFAULT_THEME_ID,
  customThemes: [],
  colorMode: "light",
  previewMode: "true_paper",
  sidebarOpen: true,
  activeConversationId: null,

  conversations: [],
  projects: [],
  artifacts: [],

  providers: [],
  models: [],
  messagesByConversation: {},
  messageSnapshotsByConversation: {},
  streamingByConversation: {},
  queuedFollowUpsByConversation: {},
  attachmentsByConversation: {},
  contextUsageByConv: {},
  selectedModelId: null,
  defaultModelId: null,
  selectedEffort: "auto",
  localProbe: null,

  openArtifactId: null,
  splitRatio: 0.38,
  lastRightPane: null,
  agentActivity: { active: false, label: "", targetKind: null },

  browserOpen: false,
  browserTabs: [],
  browserActiveTabId: "",
  browserAiStatus: null,

  artifactComments: {},
  artifactVersions: {},
  docStream: null,
  lastExport: null,

  memories: [],
  mcpServers: [],
  mcpHealthById: {},
  scheduledTasks: [],
  openPdf: null,
  pdfOpen: false,
  skills: [],
  usageSummary: null,
  showTps: false,
  showComposerWren: false,
  liveTps: null,
  lastTps: null,
  pendingHumanHelp: null,
  updateInfo: null,
  updateDismissed: false,
  agentStatus: null,
  checkingUpdate: false,
  installingUpdate: false,
  updateStatus: null,

  loadBootstrap: async () => {
    set({ loading: true, error: null });
    try {
      const bootstrap = await getAppBootstrap();
      const theme = asTheme(bootstrap.settings["theme"]);
      const customThemes = parseCustomThemesJson(bootstrap.settings["customThemes"]);
      const colorMode = asColorMode(bootstrap.settings["colorMode"]);
      const previewMode = resolvePreviewMode(
        bootstrap.settings["previewMode"],
        colorMode,
        get().previewMode,
      );
      const rawDefaultModelId = bootstrap.settings["defaultModelId"]?.trim();
      const savedDefaultModelId = rawDefaultModelId ? rawDefaultModelId : null;
      const savedDefaultValid =
        !!savedDefaultModelId &&
        bootstrap.models.some((m) => m.id === savedDefaultModelId && m.enabled);
      const showTps = bootstrap.settings["show_tps"] === "true";
      set({
        bootstrap,
        loading: false,
        theme,
        customThemes,
        colorMode,
        previewMode,
        showTps,
        showComposerWren: bootstrap.settings["show_composer_wren"] === "true",
        conversations: bootstrap.conversations,
        projects: bootstrap.projects,
        artifacts: bootstrap.artifacts,
        providers: bootstrap.providers,
        models: bootstrap.models,
        defaultModelId: savedDefaultModelId,
        selectedModelId: savedDefaultValid
          ? (savedDefaultModelId as string)
          : (get().selectedModelId ??
            bootstrap.models.find((m) => m.enabled)?.id ??
            null),
        activeConversationId: null,
      });
      // Subscribe to `scheduler://task_due` (Tauri only; no-op in browser
      // fallback) so due scheduled tasks refresh the conversation list.
      ensureSchedulerListener();
      // Subscribe to `agent://human_help_needed` (Tauri only) so a live-
      // browser human gate opens the Browser pane immediately.
      ensureHumanHelpListener();
      // M5/M6 lists load best-effort so an older backend without those
      // commands does not block the workspace from opening.
      const [memoriesRes, mcpRes, tasksRes, skillsRes, usageRes] = await Promise.allSettled([
        ipcListMemories(),
        ipcListMcpServers(),
        ipcListScheduledTasks(),
        ipcListSkills(),
        ipcGetUsageSummary(undefined),
      ]);
      set({
        ...(memoriesRes.status === "fulfilled" ? { memories: memoriesRes.value } : {}),
        ...(mcpRes.status === "fulfilled" ? { mcpServers: mcpRes.value } : {}),
        ...(tasksRes.status === "fulfilled" ? { scheduledTasks: tasksRes.value } : {}),
        ...(skillsRes.status === "fulfilled" ? { skills: skillsRes.value } : {}),
        ...(usageRes.status === "fulfilled" ? { usageSummary: usageRes.value } : {}),
      });
    } catch (e) {
      set({
        loading: false,
        error: e instanceof Error ? e.message : String(e),
      });
    }
  },

  refreshConversations: async () => {
    const conversations = await listConversations();
    set({ conversations });
  },

  refreshProjects: async () => {
    const projects = await listProjects();
    set({ projects });
  },

  refreshArtifacts: async () => {
    const artifacts = await listArtifacts();
    set({ artifacts });
  },

  refreshSettings: async () => {
    const settings = await getSettings();
    const rawDefaultModelId = settings["defaultModelId"]?.trim();
    const savedDefaultModelId = rawDefaultModelId ? rawDefaultModelId : null;
    const hasSavedDefault = "defaultModelId" in settings;
    const s = get();
    const savedDefaultValid =
      !!savedDefaultModelId && s.models.some((m) => m.id === savedDefaultModelId && m.enabled);
    const currentSelectedValid =
      !!s.selectedModelId && s.models.some((m) => m.id === s.selectedModelId && m.enabled);
    const nextSelectedModelId = savedDefaultValid
      ? (savedDefaultModelId as string)
      : currentSelectedValid
        ? s.selectedModelId
        : (s.models.find((m) => m.enabled)?.id ?? null);
    const nextColorMode = asColorMode(settings["colorMode"]);
    set({
      theme: asTheme(settings["theme"]),
      customThemes: parseCustomThemesJson(settings["customThemes"]),
      colorMode: nextColorMode,
      previewMode: resolvePreviewMode(settings["previewMode"], nextColorMode, s.previewMode),
      showTps: "show_tps" in settings ? settings["show_tps"] === "true" : s.showTps,
      showComposerWren: "show_composer_wren" in settings
        ? settings["show_composer_wren"] === "true"
        : s.showComposerWren,
      defaultModelId: hasSavedDefault ? savedDefaultModelId : s.defaultModelId,
      selectedModelId: nextSelectedModelId,
    });
  },

  setTheme: (theme) => {
    if (get().theme !== theme) set({ theme });
    persistSetting("theme", theme);
    return Promise.resolve();
  },

  setThemeAndMode: (theme, mode) => {
    const s = get();
    const patch: Partial<KotobaState> = {};
    if (s.theme !== theme) patch.theme = theme;
    if (mode && s.colorMode !== mode) patch.colorMode = mode;
    // Until the user explicitly picks a preview, the default follows the
    // mode: themed in dark, true-export (light paper) in light.
    if (mode && !previewModeExplicit) patch.previewMode = defaultPreviewMode(mode);
    if (patch.theme !== undefined || patch.colorMode !== undefined || patch.previewMode !== undefined) set(patch);
    persistSetting("theme", theme);
    if (mode) persistSetting("colorMode", mode);
    return Promise.resolve();
  },

  installCustomTheme: async (manifest) => {
    const clean: ThemeExtensionManifest = { ...manifest, builtin: false };
    const existing = get().customThemes;
    const next = [...existing.filter((t) => t.id !== clean.id), clean];
    set({ customThemes: next });
    persistSetting("customThemes", JSON.stringify(next));
  },

  removeCustomTheme: async (themeId) => {
    const next = get().customThemes.filter((t) => t.id !== themeId);
    const shouldReset = get().theme === themeId;
    set({ customThemes: next, ...(shouldReset ? { theme: DEFAULT_THEME_ID } : {}) });
    persistSetting("customThemes", JSON.stringify(next));
    if (shouldReset) persistSetting("theme", DEFAULT_THEME_ID);
  },

  setColorMode: (colorMode) => {
    const patch: Partial<KotobaState> = {};
    if (get().colorMode !== colorMode) patch.colorMode = colorMode;
    if (!previewModeExplicit) patch.previewMode = defaultPreviewMode(colorMode);
    if (Object.keys(patch).length > 0) set(patch);
    persistSetting("colorMode", colorMode);
    return Promise.resolve();
  },

  setPreviewMode: (mode) => {
    previewModeExplicit = true;
    storePreviewModePreference(mode);
    if (get().previewMode !== mode) set({ previewMode: mode });
    persistSetting("previewMode", mode);
    return Promise.resolve();
  },

  setShowComposerWren: (showComposerWren) => {
    set({ showComposerWren });
    persistSetting("show_composer_wren", String(showComposerWren));
  },

  setSidebarOpen: (sidebarOpen) => set({ sidebarOpen }),

  toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),

  setActiveConversation: (activeConversationId) => {
    const s = get();
    // Switching chats starts clean: another chat's artifact/PDF/browser must
    // never ride along. The open artifact survives only if it already
    // belongs to the conversation being opened.
    if (s.activeConversationId !== activeConversationId) {
      const hadBrowserSession = s.browserOpen || s.browserTabs.length > 0;
      set((st) => ({
        activeConversationId,
        ...cleanChatStartPatch(st, activeConversationId),
      }));
      if (hadBrowserSession) resetBrowserSessionBestEffort();
      return;
    }
    set({ activeConversationId });
  },

  newConversation: async (input) => {
    const conversation = await createConversation(input ?? {});
    const stNow = get();
    const hadBrowserSession = stNow.browserOpen || stNow.browserTabs.length > 0;
    set((s) => ({
      conversations: [conversation, ...s.conversations],
      activeConversationId: conversation.id,
      ...cleanChatStartPatch(s, conversation.id),
    }));
    if (hadBrowserSession) resetBrowserSessionBestEffort();
    return conversation;
  },

  patchConversation: async (id, patch) => {
    const updated = await updateConversation(id, patch);
    set((s) => ({
      conversations: s.conversations.map((c) => (c.id === id ? updated : c)),
    }));
  },

  removeConversation: async (id) => {
    await deleteConversation(id);
    // Drop every per-conversation cache entry: a deleted chat must not leave
    // a streaming ghost, a TPS tracker, buffered deltas or a message list that
    // the UI could resurrect through a stale selector.
    dropTpsTracker(id);
    browserMessageSnapshots.delete(id);
    dispatchingFollowUpConvIds.delete(id);
    pendingStreamDeltas.delete(id);
    for (const [messageId] of streamedFinals) {
      if (messageId.startsWith(`${id}:`)) streamedFinals.delete(messageId);
    }
    set((s) => {
      const { [id]: _messages, ...messagesByConversation } = s.messagesByConversation;
      const { [id]: _snapshots, ...messageSnapshotsByConversation } =
        s.messageSnapshotsByConversation;
      const { [id]: _streaming, ...streamingByConversation } = s.streamingByConversation;
      const { [id]: _attachments, ...attachmentsByConversation } = s.attachmentsByConversation;
      const { [id]: _usage, ...contextUsageByConv } = s.contextUsageByConv;
      return {
        conversations: s.conversations.filter((c) => c.id !== id),
        activeConversationId:
          s.activeConversationId === id ? null : s.activeConversationId,
        messagesByConversation,
        messageSnapshotsByConversation,
        streamingByConversation,
        queuedFollowUpsByConversation: clearConversationFollowUps(
          s.queuedFollowUpsByConversation,
          id,
        ),
        attachmentsByConversation,
        contextUsageByConv,
      };
    });
  },

  newProject: async (input) => {
    const project = await createProject(input);
    set((s) => ({ projects: [project, ...s.projects] }));
    return project;
  },

  removeProject: async (id) => {
    await deleteProject(id);
    set((s) => ({ projects: s.projects.filter((p) => p.id !== id) }));
  },

  setProjectMountMode: async (projectId, mountMode) => {
    const updated = await ipcSetProjectMountMode(projectId, mountMode);
    set((s) => ({ projects: s.projects.map((p) => (p.id === projectId ? updated : p)) }));
    return updated;
  },

  // --- M1 actions ---

  refreshProviders: async () => {
    const providers = await listProviders();
    set({ providers });
  },

  probeLocalProviders: async () => {
    const localProbe = await detectLocalProviders();
    set({ localProbe });
  },

  addProvider: async (input) => {
    const provider = await addProvider(input);
    set((s) => ({ providers: [...s.providers, provider] }));
    return provider;
  },

  editProvider: async (input) => {
    const updated = await ipcUpdateProvider(input);
    set((s) => ({
      providers: s.providers.some((p) => p.id === updated.id)
        ? s.providers.map((p) => (p.id === updated.id ? updated : p))
        : [...s.providers, updated],
    }));
    return updated;
  },

  removeProvider: async (id) => {
    await deleteProvider(id);
    set((s) => {
      const models = s.models.filter((m) => m.provider_id !== id);
      return {
        providers: s.providers.filter((p) => p.id !== id),
        models,
        selectedModelId: reconcileSelectedModel(models, s.selectedModelId),
      };
    });
  },

  syncProviderModels: async (providerId) => {
    const synced = await validateAndSyncModels(providerId);
    set((s) => {
      const models = [...s.models.filter((m) => m.provider_id !== providerId), ...synced];
      return {
        models,
        selectedModelId: reconcileSelectedModel(models, s.selectedModelId),
      };
    });
  },

  addCustomModel: async (providerId, modelId, displayName) => {
    const model = await ipcAddManualModel(providerId, modelId, displayName);
    set((s) => ({
      models: s.models.some((m) => m.id === model.id)
        ? s.models.map((m) => (m.id === model.id ? model : m))
        : [...s.models, model],
    }));
    return model;
  },

  toggleModel: async (modelId, enabled) => {
    const updated = await setModelEnabled(modelId, enabled);
    set((s) => {
      const models = s.models.map((m) => (m.id === modelId ? updated : m));
      return {
        models,
        selectedModelId: reconcileSelectedModel(models, s.selectedModelId),
      };
    });
  },

  bulkToggleModels: async (providerId, mode) => {
    const synced = await bulkSetModelsEnabled(providerId, mode);
    set((s) => {
      const models = [...s.models.filter((m) => m.provider_id !== providerId), ...synced];
      return {
        models,
        selectedModelId: reconcileSelectedModel(models, s.selectedModelId),
      };
    });
  },

  loadMessages: async (conversationId) => {
    const messages = await listMessages(conversationId);
    set((s) => ({
      messagesByConversation: { ...s.messagesByConversation, [conversationId]: messages },
    }));
    // Snapshots survive restarts in the backend, so refresh them alongside
    // the transcript; a snapshot-load failure must never block the chat.
    await get().loadMessageSnapshots(conversationId).catch(() => undefined);
  },

  sendMessage: async (conversationId, content) => {
    dropTpsTracker(conversationId);
    const started = createStreamTurn(null);
    set((s) => ({
      liveTps: null,
      agentStatus: null,
      streamingByConversation: {
        ...s.streamingByConversation,
        [conversationId]: toStreamingState(started),
      },
    }));
    try {
      await ensureStreamListener();
      ensureAgentUiListener();
      const result = await sendChatMessage({
        conversation_id: conversationId,
        content,
        model_id: get().selectedModelId,
        effort: get().selectedEffort,
      });
      // INV-F1: the backend can finish the turn and emit `done` *before* this
      // promise resolves, so the `done` handler had no row to patch and parked
      // the finished text in `streamedFinals`. Apply it to the placeholder
      // here so a fast model never renders an empty assistant bubble.
      const assistantMessage = takeStreamedFinal(
        conversationId,
        result.assistant_message,
      );
      set((s) => {
        // Upsert by id: a reload that raced the send (edit/regenerate) may have
        // already inserted these rows, and a blind append would duplicate them.
        const next = [...(s.messagesByConversation[conversationId] ?? [])];
        for (const row of [result.user_message, assistantMessage]) {
          const at = next.findIndex((m) => m.id === row.id);
          if (at === -1) next.push(row);
          else next[at] = row;
        }
        return {
          agentStatus: null,
          messagesByConversation: {
            ...s.messagesByConversation,
            [conversationId]: next,
          },
        };
      });
    } catch (e) {
      const raw = friendlyChatError(e instanceof Error ? e.message : String(e));
      // A stop request rejects the invoke: that is the neutral `stopped` phase,
      // not a red error banner over the user's own decision.
      const cancelled = isCancellationError(raw);
      const failed = cancelled
        ? reduceStreamEvent(
            getStreamTurn(conversationId) ?? createStreamTurn(null),
            { type: "cancel" },
          )
        : reduceStreamEvent(
            getStreamTurn(conversationId) ?? createStreamTurn(null),
            { type: "error", error: raw },
          );
      set((s) => ({
        agentStatus: null,
        streamingByConversation: {
          ...s.streamingByConversation,
          [conversationId]: toStreamingState(failed),
        },
        queuedFollowUpsByConversation: pauseQueuedFollowUps(
          s.queuedFollowUpsByConversation,
          conversationId,
          cancelled ? "stopped" : "error",
          cancelled ? "Stopped before sending. Ready when you are." : raw,
        ),
      }));
      // A real send failure must reach the caller: the composer only restores
      // the user's draft (and attachments) from its own catch block. A stop is
      // the user's own decision on a turn that *was* sent, so it resolves.
      if (!cancelled) throw new Error(raw);
    } finally {
      // Sending can claim pending attachments even when the turn fails.
      void get().loadAttachments(conversationId).catch((err) =>
        console.warn("[attachments] failed to refresh after sending", err),
      );
    }
  },

  editAndResendMessage: async (conversationId, messageId, newContent) => {
    const trimmed = newContent.trim();
    if (!trimmed) return;
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    const msgs = get().messagesByConversation[conversationId] ?? [];
    const anchorOffset = msgs.findIndex((m) => m.id === messageId);
    if (anchorOffset === -1) return;
    // A05 reversible edit: capture the outgoing tail BEFORE truncating.
    // In Tauri the backend snapshots atomically inside the truncate
    // transaction; the browser fallback keeps the same snapshot in-memory.
    if (!isTauri()) captureBrowserSnapshot(conversationId, anchorOffset, msgs.slice(anchorOffset));
    try {
      await ipcTruncateMessagesFrom(conversationId, messageId);
      await reloadAfterTruncate(conversationId);
      await get().loadMessageSnapshots(conversationId).catch(() => undefined);
      await get().sendMessage(conversationId, trimmed);
    } catch (err) {
      // Provider/send failure: put the original tail back instead of
      // leaving the user with a hole where their turns used to be.
      await restoreLatestSnapshotForTurn(conversationId, anchorOffset).catch((restoreErr) =>
        console.warn("[edit] failed to restore the previous version", restoreErr),
      );
      throw err;
    }
    // A cancelled send resolves (neutral `stopped` phase) rather than
    // throwing, so restore explicitly: the original turns come back.
    if (get().streamingByConversation[conversationId]?.phase === "stopped") {
      await restoreLatestSnapshotForTurn(conversationId, anchorOffset).catch((restoreErr) =>
        console.warn("[edit] failed to restore the previous version", restoreErr),
      );
    }
    await get().loadMessageSnapshots(conversationId).catch(() => undefined);
  },

  regenerateFromMessage: async (conversationId, assistantMessageId) => {
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    const msgs = get().messagesByConversation[conversationId] ?? [];
    const idx = msgs.findIndex((m) => m.id === assistantMessageId);
    if (idx === -1) return;
    let prompt: string | null = null;
    let promptId: string | null = null;
    let anchorOffset = -1;
    for (let i = idx - 1; i >= 0; i -= 1) {
      if (msgs[i].role === "user") {
        prompt = msgs[i].content;
        promptId = msgs[i].id;
        anchorOffset = i;
        break;
      }
    }
    if (!prompt?.trim() || !promptId || anchorOffset === -1) return;
    // A05 reversible regeneration: the original assistant response AND
    // every subsequent turn are snapshotted before the truncate, never
    // destroyed up-front. See `editAndResendMessage` for the restore paths.
    if (!isTauri()) captureBrowserSnapshot(conversationId, anchorOffset, msgs.slice(anchorOffset));
    try {
      await ipcTruncateMessagesFrom(conversationId, promptId);
      await reloadAfterTruncate(conversationId);
      await get().loadMessageSnapshots(conversationId).catch(() => undefined);
      await get().sendMessage(conversationId, prompt.trim());
    } catch (err) {
      await restoreLatestSnapshotForTurn(conversationId, anchorOffset).catch((restoreErr) =>
        console.warn("[regenerate] failed to restore the previous version", restoreErr),
      );
      throw err;
    }
    if (get().streamingByConversation[conversationId]?.phase === "stopped") {
      await restoreLatestSnapshotForTurn(conversationId, anchorOffset).catch((restoreErr) =>
        console.warn("[regenerate] failed to restore the previous version", restoreErr),
      );
    }
    await get().loadMessageSnapshots(conversationId).catch(() => undefined);
  },

  forkAtMessage: async (conversationId, upToMessageId) => {
    if (get().streamingByConversation[conversationId]?.isStreaming) {
      throw new Error("cannot fork while a response is streaming");
    }
    const forked = await ipcForkConversationFrom(conversationId, upToMessageId);
    set((s) => ({
      conversations: s.conversations.some((c) => c.id === forked.id)
        ? s.conversations
        : [forked, ...s.conversations],
      activeConversationId: forked.id,
    }));
    // The fork itself succeeded, so a failed transcript load is reported as a
    // retryable cache miss (Home reloads it) rather than a fork failure — but
    // the stale entry must not linger, or the new chat would render the parent
    // conversation's rows.
    await get().loadMessages(forked.id).catch((err) => {
      forgetConversationMessages(forked.id);
      console.warn("[fork] could not load the forked transcript", err);
    });
    return forked;
  },

  loadMessageSnapshots: async (conversationId) => {
    if (!isTauri()) {
      const snapshots = browserMessageSnapshots.get(conversationId) ?? [];
      set((s) => ({
        messageSnapshotsByConversation: {
          ...s.messageSnapshotsByConversation,
          [conversationId]: snapshots,
        },
      }));
      return;
    }
    const snapshots = await tauriInvoke<MessageSnapshot[]>("list_conversation_snapshots", {
      conversationId,
    });
    set((s) => ({
      messageSnapshotsByConversation: {
        ...s.messageSnapshotsByConversation,
        [conversationId]: snapshots,
      },
    }));
  },

  restoreMessageSnapshot: async (conversationId, snapshotId) => {
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    if (!isTauri()) {
      const snapshots =
        get().messageSnapshotsByConversation[conversationId] ??
        browserMessageSnapshots.get(conversationId) ??
        [];
      const snapshot = snapshots.find((sn) => sn.id === snapshotId);
      if (!snapshot) return;
      const payload = parseSnapshotPayload(snapshot);
      const current = get().messagesByConversation[conversationId] ?? [];
      const outgoing = current.slice(snapshot.anchor_offset);
      // Switching versions captures the outgoing tail (deduped), exactly
      // like the backend, so prev/next stays symmetric in the fallback.
      const nextSnapshots =
        outgoing.length > 0 && messageTailKey(outgoing) !== messageTailKey(payload)
          ? captureBrowserSnapshot(conversationId, snapshot.anchor_offset, outgoing)
          : snapshots;
      set((s) => ({
        messagesByConversation: {
          ...s.messagesByConversation,
          [conversationId]: [...current.slice(0, snapshot.anchor_offset), ...payload],
        },
        messageSnapshotsByConversation: {
          ...s.messageSnapshotsByConversation,
          [conversationId]: nextSnapshots,
        },
      }));
      return;
    }
    const messages = await tauriInvoke<Message[]>("restore_conversation_snapshot", {
      conversationId,
      snapshotId,
    });
    set((s) => ({
      messagesByConversation: { ...s.messagesByConversation, [conversationId]: messages },
    }));
    // The restore captured the outgoing tail as a new snapshot; refresh so
    // the version switcher can offer the way back immediately.
    await get().loadMessageSnapshots(conversationId).catch((err) =>
      console.warn("[snapshots] failed to refresh after restore", err),
    );
  },

  cancelStream: async (conversationId) => {
    // Optimistic stop: the guard banner and the composer's Stop button must
    // react the moment the user asks, not whenever the terminal event lands.
    // Buffered deltas for this chat are dropped so a late frame cannot flip
    // it back to streaming — and the reducer's absorbing `stopped` phase makes
    // that structurally impossible even if a frame already slipped through.
    pendingStreamDeltas.delete(conversationId);
    dropTpsTracker(conversationId);
    set((s) => {
      const prev = s.streamingByConversation[conversationId];
      if (!prev || !prev.isStreaming) return {};
      const stopped = reduceStreamEvent(viewToTurnState(prev), { type: "cancel" });
      return {
        agentStatus: null,
        streamingByConversation: {
          ...s.streamingByConversation,
          [conversationId]: toStreamingState(stopped),
        },
        queuedFollowUpsByConversation: pauseQueuedFollowUps(
          s.queuedFollowUpsByConversation,
          conversationId,
          "stopped",
          "Stopped before sending. Ready when you are.",
        ),
      };
    });
    await cancelChatStream(conversationId);
  },

  enqueueFollowUp: (conversationId, input) => {
    const res = enqueueFollowUpPure(get().queuedFollowUpsByConversation, conversationId, input);
    if (!res.enqueued) return null;
    set({ queuedFollowUpsByConversation: res.map });
    return res.enqueued;
  },

  removeQueuedFollowUp: (conversationId, followUpId) => {
    const res = removeFollowUpPure(get().queuedFollowUpsByConversation, conversationId, followUpId);
    if (!res.removed) return null;
    set({ queuedFollowUpsByConversation: res.map });
    return res.removed;
  },

  stopAndSendFollowUp: async (conversationId, followUpId) => {
    if (!conversationId || dispatchingFollowUpConvIds.has(conversationId)) return;
    const { map, removed } = removeFollowUpPure(
      get().queuedFollowUpsByConversation,
      conversationId,
      followUpId,
    );
    if (!removed) return;
    set({ queuedFollowUpsByConversation: map });
    dispatchingFollowUpConvIds.add(conversationId);
    try {
      const isStreaming = Boolean(get().streamingByConversation[conversationId]?.isStreaming);
      if (isStreaming) {
        await get().cancelStream(conversationId).catch(() => undefined);
      }
      await get().sendMessage(conversationId, removed.text);
    } catch (err) {
      const reason = friendlyChatError(err instanceof Error ? err.message : String(err));
      set((s) => ({
        queuedFollowUpsByConversation: requeuePausedFollowUp(
          s.queuedFollowUpsByConversation,
          conversationId,
          removed,
          "paused_error",
          reason || "Could not send your queued follow-up.",
        ),
      }));
    } finally {
      dispatchingFollowUpConvIds.delete(conversationId);
    }
  },

  retryQueuedFollowUp: async (conversationId, followUpId) => {
    if (!conversationId || dispatchingFollowUpConvIds.has(conversationId)) return;
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    const { map, removed } = removeFollowUpPure(
      get().queuedFollowUpsByConversation,
      conversationId,
      followUpId,
    );
    if (!removed) return;
    set({ queuedFollowUpsByConversation: map });
    await dispatchClaimedFollowUp(conversationId, removed);
  },

  compactConversation: async (conversationId) => {
    // Manual compaction (`compact_conversation`): the backend summarizes the
    // persisted transcript, so refresh the ring from the returned telemetry and
    // reload the (now shorter) thread when rows were actually compacted.
    const result = await ipcCompactConversation(conversationId);
    const usage: ContextUsageState = {
      tokensUsed: Math.max(0, Math.floor(result.tokens_used) || 0),
      contextWindow: Math.max(0, Math.floor(result.context_window) || 0),
      compacted: Boolean(result.compacted),
      updatedAt: Date.now(),
    };
    set((s) => ({
      contextUsageByConv: { ...s.contextUsageByConv, [conversationId]: usage },
    }));
    if (result.messages_compacted > 0) {
      await get()
        .loadMessages(conversationId)
        .catch((err) => console.warn("[compact] could not reload the thread", err));
    }
    return usage;
  },

  setSelectedModel: (selectedModelId) => set({ selectedModelId }),
  setDefaultModel: (modelId) => {
    // Synchronous state update so every picker reflects the new default
    // immediately; persistence is fire-and-forget (coalesced).
    set({ defaultModelId: modelId ?? null, selectedModelId: modelId ?? null });
    persistSetting("defaultModelId", modelId ?? "");
    return Promise.resolve();
  },
  setSelectedEffort: (selectedEffort) => set({ selectedEffort }),

  // --- File attachments (#1) ---

  attachFile: async (conversationId, filename, mimeType, base64Data) => {
    const attachment = await ipcAttachFileBytes(conversationId, filename, mimeType, base64Data);
    set((s) => {
      const existing = s.attachmentsByConversation[conversationId] ?? [];
      if (existing.some((a) => a.id === attachment.id)) return {};
      return {
        attachmentsByConversation: {
          ...s.attachmentsByConversation,
          [conversationId]: [...existing, attachment],
        },
      };
    });
    return attachment;
  },

  loadAttachments: async (conversationId) => {
    const attachments = await ipcListAttachments(conversationId);
    set((s) => ({
      attachmentsByConversation: {
        ...s.attachmentsByConversation,
        [conversationId]: attachments,
      },
    }));
    return attachments;
  },

  removeAttachment: async (id, conversationId) => {
    // Accept both (attachmentId) / (attachmentId, conversationId) and the
    // reversed (conversationId, attachmentId) order for robustness.
    let attachmentId = id;
    let convId = conversationId;
    const known = get().attachmentsByConversation[id];
    if (conversationId && known && known.some((a) => a.id === conversationId)) {
      attachmentId = conversationId;
      convId = id;
    }
    await ipcDeleteAttachment(attachmentId);
    set((s) => {
      const next: Record<string, Attachment[]> = {};
      for (const [key, list] of Object.entries(s.attachmentsByConversation)) {
        next[key] =
          convId && key !== convId ? list : list.filter((a) => a.id !== attachmentId);
      }
      return { attachmentsByConversation: next };
    });
  },

  // --- M2 actions ---

  // Opening an artifact takes the right pane, so the browser goes away and
  // the native child WebView is hidden (it would otherwise cover the studio).
  openArtifact: (id) => {
    const wasBrowserOpen = get().browserOpen;
    set((s) => ({
      openArtifactId: id,
      browserOpen: false,
      pdfOpen: false,
      lastRightPane: id ? { type: "artifact", id } : s.lastRightPane,
    }));
    if (wasBrowserOpen) void hideBrowserWebview().catch(() => {});
  },

  openPdfFile: async () => {
    const picked = await ipcPickLocalPdf();
    if (!picked) return;
    const doc = await ipcReadLocalPdf(picked);
    const wasBrowserOpen = get().browserOpen;
    set({
      openPdf: {
        path: doc.path,
        name: doc.name,
        base64: doc.base64,
        textPreview: doc.text_preview,
        byteLen: doc.byte_len,
      },
      pdfOpen: true,
      openArtifactId: null,
      browserOpen: false,
    });
    if (wasBrowserOpen) void hideBrowserWebview().catch(() => {});
  },

  openPdfPane: () => {
    const wasBrowserOpen = get().browserOpen;
    set({ pdfOpen: true, openArtifactId: null, browserOpen: false });
    if (wasBrowserOpen) void hideBrowserWebview().catch(() => {});
  },

  closePdfPane: () => set({ pdfOpen: false }),

  reopenRightPane: () => {
    const s = get();
    const last = s.lastRightPane;
    if (last?.type === "artifact") {
      const match = s.artifacts.find((a) => a.id === last.id);
      if (match && (!s.activeConversationId || match.conversation_id === s.activeConversationId)) {
        s.openArtifact(match.id);
        return;
      }
    }
    if (last?.type === "browser") {
      s.openBrowserPane();
      return;
    }
    const convArtifact = s.activeConversationId
      ? s.artifacts.find((a) => a.conversation_id === s.activeConversationId)
      : null;
    if (convArtifact) {
      s.openArtifact(convArtifact.id);
      return;
    }
    s.openBrowserPane();
  },

  // --- M4 actions (browser pane) ---

  openBrowserPane: (url) => {
    const s = get();
    const target = url?.trim() ? url.trim() : DEFAULT_BROWSER_URL;
    if (s.browserTabs.length === 0) {
      const tab = makeBrowserTab(target);
      set({
        openArtifactId: null,
        pdfOpen: false,
        browserOpen: true,
        browserTabs: [tab],
        browserActiveTabId: tab.id,
        lastRightPane: { type: "browser" },
      });
      return;
    }
    if (url?.trim()) {
      const activeId =
        s.browserActiveTabId && s.browserTabs.some((t) => t.id === s.browserActiveTabId)
          ? s.browserActiveTabId
          : (s.browserTabs[0]?.id ?? newBrowserTabId());
      set((st) => ({
        openArtifactId: null,
        pdfOpen: false,
        browserOpen: true,
        browserActiveTabId: activeId,
        lastRightPane: { type: "browser" },
        browserTabs: st.browserTabs.map((t) =>
          t.id === activeId ? { ...t, url: target, title: browserTabTitle(target) } : t,
        ),
      }));
      return;
    }
    set({ openArtifactId: null, pdfOpen: false, browserOpen: true, lastRightPane: { type: "browser" } });
  },

  closeBrowserPane: () => {
    set({ browserOpen: false, browserTabs: [], browserActiveTabId: "" });
    void hideBrowserWebview().catch(() => {});
    resetBrowserSessionBestEffort();
  },

  navigateBrowserTab: (url) => {
    const target = url.trim();
    if (!target) return;
    const s = get();
    if (s.browserTabs.length === 0) {
      const tab = makeBrowserTab(target);
      set({ browserTabs: [tab], browserActiveTabId: tab.id });
      return;
    }
    const activeId = s.browserActiveTabId;
    set((st) => ({
      browserTabs: st.browserTabs.map((t) =>
        t.id === activeId ? { ...t, url: target, title: browserTabTitle(target) } : t,
      ),
    }));
  },

  addBrowserTab: (url) => {
    const tab = makeBrowserTab(url?.trim() ? url.trim() : DEFAULT_BROWSER_URL);
    set((st) => ({
      browserTabs: [...st.browserTabs, tab],
      browserActiveTabId: tab.id,
    }));
  },

  closeBrowserTab: (id) => {
    const s = get();
    const remaining = s.browserTabs.filter((t) => t.id !== id);
    if (remaining.length === s.browserTabs.length) return;
    const activeId =
      s.browserActiveTabId === id ? (remaining[remaining.length - 1]?.id ?? "") : s.browserActiveTabId;
    const emptied = remaining.length === 0;
    set({
      browserTabs: remaining,
      browserActiveTabId: activeId,
      ...(emptied ? { browserOpen: false } : {}),
    });
    if (emptied && s.browserOpen) void hideBrowserWebview().catch(() => {});
  },

  setActiveBrowserTab: (id) => set({ browserActiveTabId: id }),

  setBrowserAiStatus: (status) => set({ browserAiStatus: status }),

  closeArtifact: () => set({ openArtifactId: null }),

  setSplitRatio: (ratio) => set({ splitRatio: Math.min(0.85, Math.max(0.15, ratio)) }),

  createNewArtifact: async (input) => {
    const artifact = await createArtifact(input);
    const wasBrowserOpen = get().browserOpen;
    set((s) => ({ artifacts: [artifact, ...s.artifacts], openArtifactId: artifact.id, pdfOpen: false, browserOpen: false }));
    if (wasBrowserOpen) void hideBrowserWebview().catch(() => {});
    void get().loadArtifactVersions(artifact.id);
    void get().loadArtifactComments(artifact.id);
    return artifact;
  },

  saveArtifact: async (id, patch) => {
    const updated = await updateArtifact(id, patch);
    set((s) => ({ artifacts: s.artifacts.map((a) => (a.id === id ? updated : a)) }));
    if (patch.save_version) void get().loadArtifactVersions(id);
    return updated;
  },

  cloneArtifact: async (id) => {
    const copy = await duplicateArtifact(id);
    set((s) => ({ artifacts: [copy, ...s.artifacts] }));
    return copy;
  },

  removeArtifact: async (id) => {
    await deleteArtifact(id);
    set((s) => ({
      artifacts: s.artifacts.filter((a) => a.id !== id),
      openArtifactId: s.openArtifactId === id ? null : s.openArtifactId,
    }));
  },

  loadArtifactVersions: async (artifactId) => {
    const versions = await listArtifactVersions(artifactId);
    set((s) => ({ artifactVersions: { ...s.artifactVersions, [artifactId]: versions } }));
  },

  restoreVersion: async (artifactId, versionId) => {
    const restored = await restoreArtifactVersion(artifactId, versionId);
    set((s) => ({ artifacts: s.artifacts.map((a) => (a.id === artifactId ? restored : a)) }));
    void get().loadArtifactVersions(artifactId);
    return restored;
  },

  loadArtifactComments: async (artifactId) => {
    const comments = await listArtifactComments(artifactId);
    set((s) => ({ artifactComments: { ...s.artifactComments, [artifactId]: comments } }));
  },

  createComment: async (artifactId, anchorText, body, author) => {
    const comment = await addArtifactComment(artifactId, anchorText, body, author);
    set((s) => ({
      artifactComments: {
        ...s.artifactComments,
        [artifactId]: [...(s.artifactComments[artifactId] ?? []), comment],
      },
    }));
    return comment;
  },

  toggleCommentResolved: async (commentId, resolved) => {
    const updated = await resolveArtifactComment(commentId, resolved);
    set((s) => {
      const next: Record<string, ArtifactComment[]> = {};
      for (const [key, list] of Object.entries(s.artifactComments)) {
        next[key] = list.map((c) => (c.id === commentId ? updated : c));
      }
      return { artifactComments: next };
    });
  },

  removeComment: async (commentId) => {
    await deleteArtifactComment(commentId);
    set((s) => {
      const next: Record<string, ArtifactComment[]> = {};
      for (const [key, list] of Object.entries(s.artifactComments)) {
        next[key] = list.filter((c) => c.id !== commentId);
      }
      return { artifactComments: next };
    });
  },

  exportCurrentArtifact: async (format, outputPath) => {
    const id = get().openArtifactId;
    if (!id) return null;
    const result = await exportArtifact(id, format, outputPath ?? null);
    set({ lastExport: result });
    return result;
  },

  exportAndOpenCurrentArtifact: async (format) => {
    const id = get().openArtifactId;
    if (!id) return null;
    const result = await exportAndOpenArtifact(id, format);
    set({ lastExport: result });
    return result;
  },

  startDocDraftStream: async (artifactId, prompt) => {
    // A previous draft's buffered deltas must never land on the new draft.
    discardPendingDocDeltas();
    set({
      docStream: {
        artifactId,
        activeSectionId: null,
        activeHeading: null,
        isStreaming: true,
        sections: [],
        streamedTextBySection: {},
        error: null,
      },
    });
    ensureDocStreamListener();
    await streamDocDraft(artifactId, prompt);
  },

  // --- M5/M6: memories ---

  refreshMemories: async () => {
    const memories = await ipcListMemories();
    set({ memories });
  },

  loadMemories: async () => {
    const memories = await ipcListMemories();
    set({ memories });
  },

  addMemory: async (content, category) => {
    const memory = await ipcAddMemory(content, category ?? "general");
    set((s) => ({ memories: [memory, ...s.memories] }));
    return memory;
  },

  createMemory: async (content, category) => {
    const memory = await ipcAddMemory(content, category ?? "general");
    set((s) => ({ memories: [memory, ...s.memories] }));
    return memory;
  },

  updateMemory: async (id, content, category) => {
    const updated = await ipcUpdateMemory(id, content, category ?? "general");
    set((s) => ({ memories: s.memories.map((m) => (m.id === id ? updated : m)) }));
    return updated;
  },

  deleteMemory: async (id) => {
    await ipcDeleteMemory(id);
    set((s) => ({ memories: s.memories.filter((m) => m.id !== id) }));
  },

  removeMemory: async (id) => {
    await ipcDeleteMemory(id);
    set((s) => ({ memories: s.memories.filter((m) => m.id !== id) }));
  },

  // --- M6: MCP plugin hub ---

  refreshMcpServers: async () => {
    const servers = await ipcListMcpServers();
    set({ mcpServers: servers });
  },

  loadMcpServers: async () => {
    const servers = await ipcListMcpServers();
    set({ mcpServers: servers });
  },

  upsertMcpServer: async (input) => {
    const saved = await ipcUpsertMcpServer(input);
    set((s) => ({
      mcpServers: s.mcpServers.some((x) => x.id === saved.id)
        ? s.mcpServers.map((x) => (x.id === saved.id ? saved : x))
        : [...s.mcpServers, saved],
    }));
    return saved;
  },

  saveMcpServer: async (input) => {
    const saved = await ipcUpsertMcpServer(input);
    set((s) => ({
      mcpServers: s.mcpServers.some((x) => x.id === saved.id)
        ? s.mcpServers.map((x) => (x.id === saved.id ? saved : x))
        : [...s.mcpServers, saved],
    }));
    return saved;
  },

  setMcpServerEnabled: async (id, enabled) => {
    const updated = await ipcSetMcpServerEnabled(id, enabled);
    set((s) => ({ mcpServers: s.mcpServers.map((x) => (x.id === id ? updated : x)) }));
    return updated;
  },

  toggleMcpServer: async (id, enabled) => {
    const updated = await ipcSetMcpServerEnabled(id, enabled);
    set((s) => ({ mcpServers: s.mcpServers.map((x) => (x.id === id ? updated : x)) }));
    return updated;
  },

  deleteMcpServer: async (id) => {
    await ipcDeleteMcpServer(id);
    set((s) => ({
      mcpServers: s.mcpServers.filter((x) => x.id !== id),
      mcpHealthById: Object.fromEntries(Object.entries(s.mcpHealthById).filter(([k]) => k !== id)),
    }));
  },

  removeMcpServer: async (id) => {
    await ipcDeleteMcpServer(id);
    set((s) => ({
      mcpServers: s.mcpServers.filter((x) => x.id !== id),
      mcpHealthById: Object.fromEntries(Object.entries(s.mcpHealthById).filter(([k]) => k !== id)),
    }));
  },

  probeMcpServer: async (command) => {
    const health = await ipcProbeMcpServer(command);
    set((s) => ({ mcpHealthById: { ...s.mcpHealthById, [command]: health } }));
    return health;
  },

  probeMcpServerById: async (id) => {
    const health = await ipcProbeMcpServerById(id);
    set((s) => ({ mcpHealthById: { ...s.mcpHealthById, [id]: health } }));
    return health;
  },

  // --- M6: scheduled tasks ---

  refreshScheduledTasks: async () => {
    const tasks = await ipcListScheduledTasks();
    set({ scheduledTasks: tasks });
  },

  loadScheduledTasks: async () => {
    const tasks = await ipcListScheduledTasks();
    set({ scheduledTasks: tasks });
  },

  createScheduledTask: async (input) => {
    const task = await ipcCreateScheduledTask(input);
    set((s) => ({ scheduledTasks: [...s.scheduledTasks, task] }));
    return task;
  },

  setScheduledTaskEnabled: async (id, enabled) => {
    const updated = await ipcSetScheduledTaskEnabled(id, enabled);
    set((s) => ({ scheduledTasks: s.scheduledTasks.map((t) => (t.id === id ? updated : t)) }));
    return updated;
  },

  toggleScheduledTask: async (id, enabled) => {
    const updated = await ipcSetScheduledTaskEnabled(id, enabled);
    set((s) => ({ scheduledTasks: s.scheduledTasks.map((t) => (t.id === id ? updated : t)) }));
    return updated;
  },

  deleteScheduledTask: async (id) => {
    await ipcDeleteScheduledTask(id);
    set((s) => ({ scheduledTasks: s.scheduledTasks.filter((t) => t.id !== id) }));
  },

  removeScheduledTask: async (id) => {
    await ipcDeleteScheduledTask(id);
    set((s) => ({ scheduledTasks: s.scheduledTasks.filter((t) => t.id !== id) }));
  },

  runScheduledTaskNow: async (id) => {
    const conversation = await ipcRunScheduledTaskNow(id);
    set((s) => ({
      conversations: s.conversations.some((c) => c.id === conversation.id)
        ? s.conversations
        : [conversation, ...s.conversations],
    }));
    void get().refreshScheduledTasks().catch(() => {});
    return conversation;
  },

  runTaskNow: async (id) => {
    const conversation = await ipcRunScheduledTaskNow(id);
    set((s) => ({
      conversations: s.conversations.some((c) => c.id === conversation.id)
        ? s.conversations
        : [conversation, ...s.conversations],
    }));
    void get().refreshScheduledTasks().catch(() => {});
    return conversation;
  },

  // --- Skills + usage ---

  refreshSkills: async () => {
    const skills = await ipcListSkills();
    set({ skills });
  },

  loadSkills: async () => {
    const skills = await ipcListSkills();
    set({ skills });
  },

  createSkill: async (input) => {
    const skill = await ipcCreateSkill(input);
    set((s) => ({ skills: s.skills.some((x) => x.id === skill.id) ? s.skills.map((x) => (x.id === skill.id ? skill : x)) : [skill, ...s.skills] }));
    return skill;
  },

  addSkill: async (input) => {
    const skill = await ipcCreateSkill(input);
    set((s) => ({ skills: s.skills.some((x) => x.id === skill.id) ? s.skills.map((x) => (x.id === skill.id ? skill : x)) : [skill, ...s.skills] }));
    return skill;
  },

  updateSkill: async (input) => {
    const updated = await ipcUpdateSkill(input);
    set((s) => ({ skills: s.skills.some((x) => x.id === updated.id) ? s.skills.map((x) => (x.id === updated.id ? updated : x)) : [updated, ...s.skills] }));
    return updated;
  },

  deleteSkill: async (id) => {
    await ipcDeleteSkill(id);
    set((s) => ({ skills: s.skills.filter((x) => x.id !== id) }));
  },

  removeSkill: async (id) => {
    await ipcDeleteSkill(id);
    set((s) => ({ skills: s.skills.filter((x) => x.id !== id) }));
  },

  setSkillEnabled: async (id, enabled) => {
    const updated = await ipcUpdateSkill({ id, enabled });
    set((s) => ({ skills: s.skills.map((x) => (x.id === id ? updated : x)) }));
    return updated;
  },

  toggleSkill: async (id, enabled) => {
    const updated = await ipcUpdateSkill({ id, enabled });
    set((s) => ({ skills: s.skills.map((x) => (x.id === id ? updated : x)) }));
    return updated;
  },

  refreshUsageSummary: async (conversationId) => {
    try {
      const usageSummary = await ipcGetUsageSummary(conversationId ?? undefined);
      set({ usageSummary });
    } catch {
      // Usage is best-effort telemetry; keep the last known value.
    }
  },

  loadUsageSummary: async (conversationId) => {
    try {
      const usageSummary = await ipcGetUsageSummary(conversationId ?? undefined);
      set({ usageSummary });
    } catch {
      // Usage is best-effort telemetry.
    }
  },

  // --- Tokens per second ---

  setShowTps: (v) => {
    if (get().showTps !== v) set({ showTps: v });
    persistSetting("show_tps", v ? "true" : "false");
    return Promise.resolve();
  },

  // --- Human-help handoff ---

  resolvePendingHumanHelp: async (resumed, note) => {
    const pending = get().pendingHumanHelp;
    if (!pending) return;
    // Clear optimistically so the banner disappears immediately, but put it
    // back if the agent-side oneshot cannot be resolved: the agent is still
    // waiting, and the user must be able to try again instead of being left
    // with a vanished gate and no way to reopen it.
    set({ pendingHumanHelp: null });
    try {
      await ipcResolveHumanHelp(pending.id, resumed, note);
    } catch (err) {
      set({ pendingHumanHelp: pending });
      throw err;
    }
  },

  // --- Stable updater ---

  checkForUpdates: async () => {
    if (get().checkingUpdate || get().installingUpdate) return;
    set({ checkingUpdate: true, updateStatus: "Checking for updates…" });
    try {
      const info = await ipcCheckForUpdate();
      set({
        updateInfo: info,
        checkingUpdate: false,
        updateDismissed: false,
        updateStatus: info.last_install?.message || (info.update_available ? null : "You're up to date."),
      });
    } catch {
      set({
        checkingUpdate: false,
        updateStatus: "Couldn't check for updates right now.",
      });
    }
  },

  installAvailableUpdate: async () => {
    const { updateInfo: info, checkingUpdate, installingUpdate } = get();
    if (!info?.update_available || checkingUpdate || installingUpdate) return;
    if (info.download_url && info.asset_name) {
      set({ installingUpdate: true, updateStatus: "Downloading update…" });
      let unlisten: (() => void) | null = null;
      try {
        unlisten = await ipcOnUpdateProgress((ev) => {
          set({ updateStatus: ev.status });
        });
        await ipcInstallUpdate();
        set({
          installingUpdate: false,
          updateStatus: "Installing update & restarting…",
        });
      } catch (e) {
        set({
          installingUpdate: false,
          updateStatus: e instanceof Error ? e.message : String(e),
        });
      } finally {
        if (unlisten) unlisten();
      }
      return;
    }
    if (info.release_url) {
      try {
        await openExternalUrl(info.release_url);
        set({ updateStatus: "Opened the releases page. Download the latest build to update." });
      } catch (e) {
        set({ updateStatus: e instanceof Error ? e.message : String(e) });
      }
    }
  },

  dismissUpdate: () => set({ updateDismissed: true }),
}));

// ---------------------------------------------------------------------------
// Transcript cache helpers (truncate / fork recovery)
// ---------------------------------------------------------------------------

/**
 * Drop one conversation's cached transcript. Used when a reload fails right
 * after a backend truncate/fork: keeping the stale rows would let a later
 * `sendMessage` append on top of the pre-truncate list and resurrect the
 * messages the user just edited, deleted, or forked away from.
 */
function forgetConversationMessages(conversationId: string): void {
  useKotobaStore.setState((s) => {
    if (!(conversationId in s.messagesByConversation)) return {};
    const next = { ...s.messagesByConversation };
    delete next[conversationId];
    return { messagesByConversation: next };
  });
}

/**
 * Re-read the transcript after a truncate. On failure the cached entry is
 * dropped and the error is propagated so the caller can keep the user's text
 * and say what happened instead of resending blind onto a stale list.
 */
async function reloadAfterTruncate(conversationId: string): Promise<void> {
  try {
    await useKotobaStore.getState().loadMessages(conversationId);
  } catch (err) {
    forgetConversationMessages(conversationId);
    throw err;
  }
}

/** Parse a snapshot's stored message payload; corrupt data yields no rows. */
export function parseSnapshotPayload(snapshot: MessageSnapshot): Message[] {
  try {
    const parsed: unknown = JSON.parse(snapshot.payload_json);
    return Array.isArray(parsed) ? (parsed as Message[]) : [];
  } catch {
    return [];
  }
}

/**
 * Identity key for a message tail, ignoring row ids: a re-sent turn gets
 * fresh ids, so version matching must compare the visible conversation
 * (role/content/thinking/tool calls/timestamp), not the row keys.
 */
export function messageTailKey(messages: Message[]): string {
  return JSON.stringify(
    messages.map((m) => [m.role, m.content, m.thinking ?? null, m.tool_calls_json ?? null, m.created_at]),
  );
}

/** Browser-fallback snapshot store (Tauri persists these in SQLite). */
const browserMessageSnapshots = new Map<string, MessageSnapshot[]>();

/**
 * Capture a tail as a browser-fallback snapshot (deduped by payload key,
 * mirroring the backend) and return the conversation's snapshot list.
 */
function captureBrowserSnapshot(
  conversationId: string,
  anchorOffset: number,
  tail: Message[],
): MessageSnapshot[] {
  const existing = browserMessageSnapshots.get(conversationId) ?? [];
  if (tail.length === 0) return existing;
  const key = messageTailKey(tail);
  const duplicate = existing.some(
    (sn) => sn.anchor_offset === anchorOffset && messageTailKey(parseSnapshotPayload(sn)) === key,
  );
  if (duplicate) return existing;
  const snapshot: MessageSnapshot = {
    id: `browser-snapshot-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
    conversation_id: conversationId,
    anchor_message_id: tail[0].id,
    anchor_offset: anchorOffset,
    payload_json: JSON.stringify(tail),
    created_at: new Date().toISOString(),
  };
  const next = [...existing, snapshot];
  browserMessageSnapshots.set(conversationId, next);
  return next;
}

/**
 * Restore the newest snapshot for one turn offset. No-op when the live
 * tail already matches it (the replacement never landed). Used to make a
 * failed/cancelled regeneration or edit cleanly reversible.
 */
async function restoreLatestSnapshotForTurn(
  conversationId: string,
  anchorOffset: number,
): Promise<void> {
  const state = useKotobaStore.getState();
  const candidates = (state.messageSnapshotsByConversation[conversationId] ?? []).filter(
    (sn) => sn.anchor_offset === anchorOffset,
  );
  const latest = candidates[candidates.length - 1];
  if (!latest) return;
  const current = state.messagesByConversation[conversationId] ?? [];
  if (messageTailKey(current.slice(anchorOffset)) === messageTailKey(parseSnapshotPayload(latest))) {
    return;
  }
  await state.restoreMessageSnapshot(conversationId, latest.id);
}

// ---------------------------------------------------------------------------
// Singleton native-listener slots
// ---------------------------------------------------------------------------
//
// Every `ensureXListener()` below must be idempotent, and the guard has to be
// set *synchronously*: the old `if (unsub) return; onX(...).then(u => unsub = u)`
// shape only became true after the listen IPC resolved, so two calls in the same
// tick (a send followed by a doc draft, a remounted caller, StrictMode) could
// register two native handlers. Both then appended to the shared delta buffer
// (doubled text), double-fired agent UI events, and the first unlisten was
// overwritten and leaked. The slot keeps the in-flight promise as its own
// sentinel and resets it on rejection so a retry is still possible.

interface ListenerSlot {
  /** Resolved unlisten for the live subscription, once the IPC resolved. */
  unsub: (() => void) | null;
  /** In-flight registration; non-null means "already subscribing". */
  pending: Promise<void> | null;
}

function createListenerSlot(): ListenerSlot {
  return { unsub: null, pending: null };
}

function subscribeOnce(
  slot: ListenerSlot,
  name: string,
  subscribe: () => Promise<() => void>,
  options?: { silent?: boolean },
): Promise<void> {
  if (slot.unsub !== null) return Promise.resolve();
  if (slot.pending !== null) return slot.pending;
  slot.pending = Promise.resolve()
    .then(subscribe)
    .then((unsub) => {
      slot.unsub = unsub;
    })
    .catch((err: unknown) => {
      // A failed listen must not leave an unhandled rejection, and must not
      // latch the guard: clear it so the next use retries.
      if (!options?.silent) {
        console.error(
          `[${name}] failed to subscribe to the native event; the next call will retry`,
          err,
        );
      }
    })
    .finally(() => {
      slot.pending = null;
    });
  return slot.pending;
}

const streamListener = createListenerSlot();

// ---------------------------------------------------------------------------
// Global `chat://stream` listener (singleton)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// rAF coalescing queue for high-frequency `chat://stream` deltas.
// `text_delta` / `thinking_delta` can arrive 60-200x/sec; committing each
// one to the store would re-render every subscriber per token. Instead we
// buffer deltas per conversation and flush them in a single setState per
// animation frame. Callers flush synchronously before any non-delta event
// so ordering (text before/after tool calls, done message content) is exact.
// ---------------------------------------------------------------------------

const pendingStreamDeltas = new Map<string, { text: string; thinking: string }>();
let cancelChatFrame: (() => void) | null = null;

/**
 * Finished turns whose `done` event landed before `sendChatMessage` resolved
 * (INV-F1). Keyed `${conversationId}:${messageId}` so deleting a conversation
 * can drop its leftovers without touching live ones.
 */
const streamedFinals = new Map<string, { text: string; thinking: string; toolCalls: ToolCallRecord[] }>();

/** StreamingState for a fresh, still-streaming turn. */
function emptyStreamingState(): StreamingState {
  return toStreamingState(createStreamTurn(null));
}

/** Normalise + commit one conversation's context telemetry into the store. */
function setContextUsage(
  conversationId: string,
  usage: { tokensUsed: number; contextWindow: number; compacted: boolean },
): void {
  const next: ContextUsageState = {
    tokensUsed: Math.max(0, Math.floor(usage.tokensUsed) || 0),
    contextWindow: Math.max(0, Math.floor(usage.contextWindow) || 0),
    compacted: Boolean(usage.compacted),
    updatedAt: Date.now(),
  };
  useKotobaStore.setState((s) => ({
    contextUsageByConv: { ...s.contextUsageByConv, [conversationId]: next },
  }));
}

/** Project the pure reducer's turn state into the render-facing store shape. */
function toStreamingState(turn: StreamTurnState): StreamingState {
  return { ...turnToViewState(turn), phase: turn.phase };
}

/** Read the current turn for a conversation as reducer state. */
function getStreamTurn(conversationId: string): StreamTurnState | null {
  const view = useKotobaStore.getState().streamingByConversation[conversationId];
  if (!view) return null;
  return viewToTurnState(view, view.phase ?? inferStreamPhase(view));
}

/** Write a reduced turn back into the store (single source of truth). */
function commitStreamTurn(conversationId: string, turn: StreamTurnState): void {
  useKotobaStore.setState({
    streamingByConversation: {
      ...useKotobaStore.getState().streamingByConversation,
      [conversationId]: toStreamingState(turn),
    },
  });
}

/**
 * Merge a streamed final into a message row. Streamed text always wins over
 * the backend's empty placeholder, and never clobbers an existing body when
 * the stream produced nothing.
 */
function mergeStreamedFinal(
  message: Message,
  final: { text: string; thinking: string; toolCalls: ToolCallRecord[] },
): Message {
  return {
    ...message,
    content: final.text || message.content,
    thinking: final.thinking || message.thinking,
    tool_calls_json:
      final.toolCalls.length > 0 ? JSON.stringify(final.toolCalls) : message.tool_calls_json,
  };
}

/** Apply (and consume) a parked streamed final for a resolved placeholder row. */
function takeStreamedFinal(conversationId: string, message: Message): Message {
  const key = `${conversationId}:${message.id}`;
  const final = streamedFinals.get(key);
  if (!final) return message;
  streamedFinals.delete(key);
  return mergeStreamedFinal(message, final);
}

function scheduleFrame(callback: () => void): () => void {
  if (typeof requestAnimationFrame === "function") {
    const frame = requestAnimationFrame(callback);
    return () => cancelAnimationFrame(frame);
  }
  const timer = setTimeout(callback, 16);
  return () => clearTimeout(timer);
}

/**
 * Minimum gap between two commits of streamed text.
 *
 * A commit replaces `streamingByConversation`, which invalidates every
 * subscriber that reads a turn object (the composer's live thread, the
 * active ChatThread tail, the doc studio). At 60fps that is 60 full render
 * passes per second for text a human reads at maybe 20 words/second; at
 * 30fps the stream still reads as continuous typing while halving the
 * render work. Deltas keep buffering between commits, so nothing is lost —
 * an ordering barrier (tool call, done, error, cancel) always flushes the
 * buffer synchronously before it is applied.
 */
const STREAM_FLUSH_MIN_INTERVAL_MS = 33;
let lastStreamFlushAt = 0;

function scheduleDeltaFlush(): void {
  if (cancelChatFrame) return;
  cancelChatFrame = scheduleFrame(() => {
    cancelChatFrame = null;
    const now = Date.now();
    if (now - lastStreamFlushAt < STREAM_FLUSH_MIN_INTERVAL_MS) {
      // Too soon since the last commit: keep coalescing and come back on a
      // following frame (no timer, so a hidden window still stops cleanly).
      scheduleDeltaFlush();
      return;
    }
    flushPendingStreamDeltas();
  });
}

/** Stable identity for the idle activity record (see `agentActivity`). */
const IDLE_AGENT_ACTIVITY: {
  active: boolean;
  label: string;
  targetKind: "doc" | "slides" | "sheet" | "design" | "whiteboard" | "browser" | null;
} = { active: false, label: "", targetKind: null };

function flushPendingStreamDeltas(): void {
  cancelChatFrame?.();
  cancelChatFrame = null;
  if (pendingStreamDeltas.size === 0) return;
  lastStreamFlushAt = Date.now();
  const pending = new Map(pendingStreamDeltas);
  pendingStreamDeltas.clear();
  useKotobaStore.setState((state) => {
    const nextByConversation: Record<string, StreamingState> = { ...state.streamingByConversation };
    for (const [convId, buf] of pending) {
      if (!buf.text && !buf.thinking) continue;
      const prev = nextByConversation[convId] ?? emptyStreamingState();
      let turn = viewToTurnState(prev, prev.phase ?? inferStreamPhase(prev));
      // Terminal phases are absorbing: a frame that arrives after `done` /
      // Stop / an error is dropped here instead of resurrecting the spinner.
      if (buf.text) turn = reduceStreamEvent(turn, { type: "text_delta", delta: buf.text });
      if (buf.thinking) {
        turn = reduceStreamEvent(turn, { type: "thinking_delta", delta: buf.thinking });
      }
      nextByConversation[convId] = toStreamingState(turn);
    }
    return { streamingByConversation: nextByConversation };
  });
}

type AgentTargetKind = "doc" | "slides" | "sheet" | "design" | "whiteboard" | "browser" | null;

const TOOL_ACTIVITY_MAP: Record<string, { label: string; kind: AgentTargetKind }> = {
  web_search: { label: "Searching sources…", kind: "browser" },
  browser_open_and_read: { label: "Reading live page…", kind: "browser" },
  browser_open: { label: "Opening live page…", kind: "browser" },
  browser_navigate: { label: "Navigating live page…", kind: "browser" },
  browser_screenshot: { label: "Capturing page screenshot…", kind: "browser" },
  browser_wait: { label: "Waiting on page…", kind: "browser" },
  browser_scroll: { label: "Scrolling page…", kind: "browser" },
  browser_click: { label: "Clicking element…", kind: "browser" },
  browser_type: { label: "Typing on page…", kind: "browser" },
  browser_highlight: { label: "Highlighting passage…", kind: "browser" },
  read_urls_batch: { label: "Reading pages in parallel…", kind: "browser" },
  browser_open_tab: { label: "Opening browser tab…", kind: "browser" },
  browser_switch_tab: { label: "Switching browser tab…", kind: "browser" },
  browser_close_tab: { label: "Closing browser tab…", kind: "browser" },
  browser_list_tabs: { label: "Checking browser tabs…", kind: "browser" },
  browser_read: { label: "Reading live page…", kind: "browser" },
  create_doc: { label: "Drafting document…", kind: "doc" },
  create_slides: { label: "Building slides…", kind: "slides" },
  create_design: { label: "Designing visual…", kind: "design" },
  create_sheet: { label: "Building spreadsheet…", kind: "sheet" },
  create_whiteboard: { label: "Drawing on whiteboard…", kind: "whiteboard" },
  update_doc: { label: "Updating document…", kind: "doc" },
  update_slides: { label: "Updating slides…", kind: "slides" },
  update_sheet: { label: "Updating spreadsheet…", kind: "sheet" },
  update_design: { label: "Updating design…", kind: "design" },
  deep_research: { label: "Deep researching…", kind: "browser" },
  export_artifact: { label: "Exporting file…", kind: null },
};

function resolveToolActivity(name: string): { label: string; kind: AgentTargetKind } {
  const direct = TOOL_ACTIVITY_MAP[name];
  if (direct) return direct;
  // Robust fallback so new / renamed tools never leave agentActivity stale:
  // any browser_* tool keeps the browser lane, artifact tools keep their lane.
  if (name.startsWith("browser_")) return { label: "Browsing page…", kind: "browser" };
  if (name.includes("whiteboard")) return { label: "Drawing on whiteboard…", kind: "whiteboard" };
  if (name.includes("slides")) return { label: "Building slides…", kind: "slides" };
  if (name.includes("sheet")) return { label: "Building spreadsheet…", kind: "sheet" };
  if (name.includes("design")) return { label: "Designing visual…", kind: "design" };
  if (name.includes("doc")) return { label: "Drafting document…", kind: "doc" };
  return { label: `Running ${name}…`, kind: null };
}

// ---------------------------------------------------------------------------
// Live tokens-per-second tracking. Tokens are estimated as chars/4 (the
// same heuristic the telemetry context meter uses) so `liveTps` can be
// computed locally from streaming text deltas even when the backend does
// not report a native `Done.tps` value. Publishing is throttled to ~150ms
// so high-frequency deltas do not re-render the telemetry bar per token.
// ---------------------------------------------------------------------------

interface TpsTracker {
  startedAt: number;
  chars: number;
  lastPublishedAt: number;
}

const tpsTrackers = new Map<string, TpsTracker>();

function estimateTps(chars: number, elapsedMs: number): number | null {
  if (elapsedMs < 200 || chars <= 0) return null;
  return (chars / 4) / (elapsedMs / 1000);
}

function trackTextDelta(convId: string, delta: string): void {
  const now = Date.now();
  let tracker = tpsTrackers.get(convId);
  if (!tracker) {
    tracker = { startedAt: now, chars: 0, lastPublishedAt: 0 };
    tpsTrackers.set(convId, tracker);
  }
  tracker.chars += delta.length;
  // The live readout is optional: when the user has it switched off, do not
  // publish (and therefore do not re-render its pill) once per 150ms.
  if (!useKotobaStore.getState().showTps) return;
  const tps = estimateTps(tracker.chars, now - tracker.startedAt);
  if (tps !== null && now - tracker.lastPublishedAt >= 150) {
    tracker.lastPublishedAt = now;
    useKotobaStore.setState({ liveTps: tps });
  }
}

function finalizeTps(convId: string, reportedTps?: number | null): number | null {
  if (typeof reportedTps === "number" && reportedTps > 0) return reportedTps;
  const tracker = tpsTrackers.get(convId);
  if (!tracker) return null;
  return estimateTps(tracker.chars, Date.now() - tracker.startedAt);
}

function dropTpsTracker(convId: string): void {
  tpsTrackers.delete(convId);
}

const dispatchingFollowUpConvIds = new Set<string>();

async function dispatchClaimedFollowUp(
  conversationId: string,
  item: QueuedFollowUp,
): Promise<void> {
  if (dispatchingFollowUpConvIds.has(conversationId)) return;
  dispatchingFollowUpConvIds.add(conversationId);
  try {
    await useKotobaStore.getState().sendMessage(conversationId, item.text);
  } catch (err) {
    const reason = friendlyChatError(err instanceof Error ? err.message : String(err));
    const cancelled = isCancellationError(reason);
    useKotobaStore.setState((s) => ({
      queuedFollowUpsByConversation: requeuePausedFollowUp(
        s.queuedFollowUpsByConversation,
        conversationId,
        item,
        cancelled ? "paused_cancelled" : "paused_error",
        cancelled
          ? "Stopped before sending. Ready when you are."
          : reason || "Could not send your queued follow-up.",
      ),
    }));
  } finally {
    dispatchingFollowUpConvIds.delete(conversationId);
  }
}

function scheduleFollowUpDispatchOnDone(conversationId: string): void {
  const state = useKotobaStore.getState();
  const { map, item } = claimNextFollowUp(
    state.queuedFollowUpsByConversation,
    conversationId,
    dispatchingFollowUpConvIds,
  );
  if (!item) return;
  // Claim immediately so a duplicate terminal event can never dispatch twice.
  useKotobaStore.setState({ queuedFollowUpsByConversation: map });
  queueMicrotask(() => {
    void dispatchClaimedFollowUp(conversationId, item);
  });
}

function ensureStreamListener(): Promise<void> {
  return subscribeOnce(streamListener, "chat://stream", () =>
    onChatStream((event: StreamEvent) => {
    const convId = event.conversation_id;
    if (event.type === "text_delta" || event.type === "thinking_delta") {
      let buf = pendingStreamDeltas.get(convId);
      if (!buf) {
        buf = { text: "", thinking: "" };
        pendingStreamDeltas.set(convId, buf);
      }
      if (event.type === "text_delta") {
        buf.text += event.delta;
        trackTextDelta(convId, event.delta);
      } else buf.thinking += event.delta;
      scheduleDeltaFlush();
      return;
    }
    // Ordering barrier: pending text/thinking must hit the store before
    // tool lifecycle / completion events are applied.
    flushPendingStreamDeltas();
    // Every non-delta transition goes through the pure reducer, which owns the
    // turn lifecycle: terminal phases (`done` / `stopped` / `error`) absorb
    // late events, and a backend `cancelled` error becomes the neutral
    // `stopped` phase instead of a red banner over the user's own Stop press.
    const turn = getStreamTurn(convId) ?? createStreamTurn(event.message_id);
    switch (event.type) {
      case "tool_call_start": {
        const mapped = resolveToolActivity(event.name);
        useKotobaStore.setState({
          agentActivity: { active: true, label: mapped.label, targetKind: mapped.kind },
          browserAiStatus: mapped.kind === "browser" ? mapped.label : useKotobaStore.getState().browserAiStatus,
        });
        commitStreamTurn(
          convId,
          reduceStreamEvent(turn, {
            type: "tool_call_start",
            toolCallId: event.tool_call_id,
            name: event.name,
            argsJson: event.args_json,
            messageId: event.message_id,
          }),
        );
        return;
      }
      case "tool_call_end":
        commitStreamTurn(
          convId,
          reduceStreamEvent(turn, {
            type: "tool_call_end",
            toolCallId: event.tool_call_id,
            resultSummary: event.result_summary,
            messageId: event.message_id,
          }),
        );
        return;
      case "done": {
        const wasAlreadyTerminal = isTerminalPhase(turn.phase);
        const finished = reduceStreamEvent(turn, {
          type: "done",
          tps: event.tps,
          messageId: event.message_id,
        });
        const finalTps = finalizeTps(convId, event.tps ?? finished.tps);
        dropTpsTracker(convId);
        const state = useKotobaStore.getState();
        const msgs = state.messagesByConversation[convId] ?? [];
        const hasRow = msgs.some((m) => m.id === event.message_id);
        const streamed = {
          text: finished.text,
          thinking: finished.thinking,
          toolCalls: finished.toolCalls,
        };
        const hasStreamed =
          Boolean(streamed.text || streamed.thinking) || streamed.toolCalls.length > 0;
        // INV-F1: when `done` beats `sendChatMessage`, the placeholder row does
        // not exist yet. Park the streamed text so `sendMessage` can merge it
        // into the row the moment the invoke resolves — never lose it.
        if (!hasRow && hasStreamed) {
          streamedFinals.set(`${convId}:${event.message_id}`, streamed);
        }
        const updatedMsgs = hasRow
          ? msgs.map((m) =>
              m.id === event.message_id ? mergeStreamedFinal(m, streamed) : m,
            )
          : msgs;
        useKotobaStore.setState({
          agentActivity: IDLE_AGENT_ACTIVITY,
          browserAiStatus: null,
          liveTps: null,
          lastTps: finalTps,
          ...(hasRow
            ? {
                messagesByConversation: {
                  ...state.messagesByConversation,
                  [convId]: updatedMsgs,
                },
              }
            : {}),
          streamingByConversation: {
            ...useKotobaStore.getState().streamingByConversation,
            [convId]: toStreamingState(finished),
          },
        });
        if (!wasAlreadyTerminal && finished.phase === "done") {
          scheduleFollowUpDispatchOnDone(convId);
        }
        return;
      }
      case "error": {
        const wasAlreadyTerminal = isTerminalPhase(turn.phase);
        dropTpsTracker(convId);
        const raw = friendlyChatError(event.error);
        const cancelled = isCancellationError(event.error);
        const nextTurn = cancelled
          ? reduceStreamEvent(turn, { type: "cancel" })
          : reduceStreamEvent(turn, { type: "error", error: raw, messageId: event.message_id });
        useKotobaStore.setState((s) => ({
          agentActivity: IDLE_AGENT_ACTIVITY,
          browserAiStatus: null,
          liveTps: null,
          streamingByConversation: {
            ...s.streamingByConversation,
            [convId]: toStreamingState(nextTurn),
          },
          ...(!wasAlreadyTerminal
            ? {
                queuedFollowUpsByConversation: pauseQueuedFollowUps(
                  s.queuedFollowUpsByConversation,
                  convId,
                  cancelled ? "stopped" : "error",
                  cancelled ? "Stopped before sending. Ready when you are." : raw,
                ),
              }
            : {}),
        }));
        return;
      }
      case "context_usage": {
        // Live context-window telemetry (reported per round by the backend and
        // whenever it auto-compacts). `contextUsageByConv` is the single source
        // of truth for the composer's context ring, so it survives turn end.
        setContextUsage(convId, {
          tokensUsed: event.tokens_used,
          contextWindow: event.context_window,
          compacted: event.compacted,
        });
        return;
      }
    }
    }),
  );
}

// ---------------------------------------------------------------------------
// Global `doc://stream` listener (singleton)
// ---------------------------------------------------------------------------

// rAF coalescing queue for `doc://stream` `section_delta` events (mirrors
// the chat queue above): `section_delta` can arrive many times per frame
// and committing each one to the store would re-render every subscriber
// per token. Deltas are buffered per section and flushed in a single
// setState per animation frame. Non-delta events (outline, section start,
// done, error) flush synchronously first so ordering, prompt sections,
// and terminal state are exact. While the window is hidden there is no
// frame to wait for, so deltas flush immediately instead of queueing
// unbounded text across the whole stream.

interface PendingDocDeltas {
  artifactId: string;
  textBySection: Map<string, string>;
  lastSectionId: string;
}

let pendingDocDeltas: PendingDocDeltas | null = null;
let cancelDocFrame: (() => void) | null = null;

function scheduleDocDeltaFlush(): void {
  if (cancelDocFrame) return;
  cancelDocFrame = scheduleFrame(() => {
    cancelDocFrame = null;
    flushPendingDocDeltas();
  });
}

function flushPendingDocDeltas(): void {
  const pending = pendingDocDeltas;
  discardPendingDocDeltas();
  if (!pending) return;
  useKotobaStore.setState((state) => {
    const cur: DocStreamState = state.docStream ?? {
      artifactId: pending.artifactId,
      activeSectionId: null,
      activeHeading: null,
      isStreaming: true,
      sections: [],
      streamedTextBySection: {},
      error: null,
    };
    // Stale artifacts (draft switched before the frame flushed) are dropped.
    if (cur.artifactId !== pending.artifactId) return {};
    const textBySection = new Map(Object.entries(cur.streamedTextBySection));
    for (const [sectionId, delta] of pending.textBySection) {
      textBySection.set(sectionId, (textBySection.get(sectionId) ?? "") + delta);
    }
    return {
      docStream: {
        ...cur,
        activeSectionId: pending.lastSectionId,
        streamedTextBySection: Object.fromEntries(textBySection),
      },
    };
  });
}

function discardPendingDocDeltas(): void {
  cancelDocFrame?.();
  cancelDocFrame = null;
  pendingDocDeltas = null;
}

const docStreamListener = createListenerSlot();

function ensureDocStreamListener(): void {
  subscribeOnce(docStreamListener, "doc://stream", () =>
    onDocStream((event: DocStreamEvent) => {
    if (event.type === "section_delta") {
      const { docStream } = useKotobaStore.getState();
      if (docStream && docStream.artifactId !== event.artifact_id) return;
      if (
        !pendingDocDeltas ||
        pendingDocDeltas.artifactId !== event.artifact_id
      ) {
        pendingDocDeltas = {
          artifactId: event.artifact_id,
          textBySection: new Map(),
          lastSectionId: event.section_id,
        };
      }
      const textBySection = pendingDocDeltas.textBySection;
      textBySection.set(event.section_id, (textBySection.get(event.section_id) ?? "") + event.delta);
      pendingDocDeltas.lastSectionId = event.section_id;
      // Hidden window: no frame will arrive, flush now so queued text
      // stays bounded (one delta) instead of growing for the whole stream.
      if (typeof document !== "undefined" && document.hidden) {
        flushPendingDocDeltas();
      } else {
        scheduleDocDeltaFlush();
      }
      return;
    }
    // Ordering barrier: pending deltas must hit the store before outline,
    // section start, and terminal events are applied.
    flushPendingDocDeltas();
    const { docStream } = useKotobaStore.getState();
    if (docStream && docStream.artifactId !== event.artifact_id) return;
    const prev: DocStreamState = docStream ?? {
      artifactId: event.artifact_id,
      activeSectionId: null,
      activeHeading: null,
      isStreaming: true,
      sections: [],
      streamedTextBySection: {},
      error: null,
    };
    switch (event.type) {
      case "outline_ready":
        useKotobaStore.setState({ docStream: { ...prev, sections: event.sections, isStreaming: true, error: null } });
        break;
      case "section_start":
        useKotobaStore.setState({
          docStream: {
            ...prev,
            activeSectionId: event.section_id,
            activeHeading: event.heading,
            streamedTextBySection: { ...prev.streamedTextBySection, [event.section_id]: prev.streamedTextBySection[event.section_id] ?? "" },
          },
        });
        break;
      case "done":
        useKotobaStore.setState({
          docStream: { ...prev, isStreaming: false, activeSectionId: null, activeHeading: null },
        });
        void listArtifacts()
          .then((artifacts) => useKotobaStore.setState({ artifacts }))
          .catch(() => {});
        void useKotobaStore.getState().loadArtifactVersions(event.artifact_id);
        break;
      case "error":
        useKotobaStore.setState({ docStream: { ...prev, isStreaming: false, error: event.error } });
        break;
    }
    }),
  );
}

// ---------------------------------------------------------------------------
// Global `scheduler://task_due` listener (singleton, Tauri only)
// ---------------------------------------------------------------------------

const schedulerListener = createListenerSlot();

function ensureSchedulerListener(): void {
  if (typeof onSchedulerTaskDue !== "function") return;
  subscribeOnce(
    schedulerListener,
    "scheduler://task_due",
    () =>
      onSchedulerTaskDue((event: SchedulerTaskDueEvent) => {
    // A scheduled task just fired (the ticker already materialized its
    // conversation in the DB): refresh lists so it appears cleanly, and
    // notify best-effort without ever throwing into the event loop.
    void useKotobaStore.getState().refreshConversations().catch(() => {});
    void useKotobaStore.getState().refreshScheduledTasks().catch(() => {});
    try {
      if (
        typeof window !== "undefined" &&
        "Notification" in window &&
        typeof Notification !== "undefined" &&
        Notification.permission === "granted"
      ) {
        new Notification("Scheduled task due", {
          body: event?.prompt?.trim() ? event.prompt : "A scheduled task is due.",
        });
      }
    } catch {
      // Notifications are best-effort only.
    }
      }),
    // Older/back-compat ipc surfaces without scheduler events stay silent.
    { silent: true },
  );
}

// ---------------------------------------------------------------------------
// Global `agent://ui` listener (live split-pane artifact & browser updates)
// ---------------------------------------------------------------------------

const agentUiListener = createListenerSlot();

function ensureAgentUiListener(): void {
  subscribeOnce(agentUiListener, "agent://ui", () =>
    onAgentUi((event: AgentUiEvent) => {
    switch (event.type) {
      case "open_artifact":
        void listArtifacts()
          .then((artifacts) => {
            useKotobaStore.setState({ artifacts });
            useKotobaStore.getState().openArtifact(event.artifact_id);
          })
          .catch(() => {
            useKotobaStore.getState().openArtifact(event.artifact_id);
          });
        break;
      case "artifacts_updated":
        void listArtifacts()
          .then((artifacts) => useKotobaStore.setState({ artifacts }))
          .catch(() => {});
        break;
      case "open_browser":
        useKotobaStore.getState().openBrowserPane(event.url);
        break;
      case "open_browser_tab": {
        const tabId = event.id ?? newBrowserTabId();
        const tabUrl = event.url;
        const tabTitle = event.title ?? browserTabTitle(tabUrl);
        const state = useKotobaStore.getState();
        if (state.browserTabs.some((t) => t.id === tabId)) {
          useKotobaStore.setState((s) => ({
            openArtifactId: null,
            browserOpen: true,
            lastRightPane: { type: "browser" },
            browserTabs: s.browserTabs.map((t) =>
              t.id === tabId ? { ...t, url: tabUrl, title: tabTitle } : t,
            ),
            browserActiveTabId: tabId,
          }));
          break;
        }
        let nextTabs = [...state.browserTabs, { id: tabId, title: tabTitle, url: tabUrl }];
        // Cap at 5 tabs: drop the oldest inactive tab(s) first.
        while (nextTabs.length > 5) {
          const dropIdx = nextTabs.findIndex(
            (t) => t.id !== state.browserActiveTabId && t.id !== tabId,
          );
          if (dropIdx === -1) break;
          nextTabs = [...nextTabs.slice(0, dropIdx), ...nextTabs.slice(dropIdx + 1)];
        }
        useKotobaStore.setState({
          openArtifactId: null,
          browserOpen: true,
          lastRightPane: { type: "browser" },
          browserTabs: nextTabs,
          browserActiveTabId: tabId,
        });
        break;
      }
      case "switch_browser_tab": {
        const state = useKotobaStore.getState();
        const match =
          state.browserTabs.find((t) => t.id === event.id) ??
          (event.url ? state.browserTabs.find((t) => t.url === event.url) : undefined);
        useKotobaStore.setState({
          openArtifactId: null,
          browserOpen: true,
          lastRightPane: { type: "browser" },
          ...(match ? { browserActiveTabId: match.id } : {}),
        });
        break;
      }
      case "close_browser_tab":
        useKotobaStore.getState().closeBrowserTab(event.id);
        break;
      case "browser_status":
        useKotobaStore.getState().setBrowserAiStatus(event.status);
        break;
      case "status": {
        const msg = (event as { status?: string; message?: string }).status
          || (event as { status?: string; message?: string }).message
          || "";
        useKotobaStore.setState({ agentStatus: msg.trim() || null });
        break;
      }
    }
    }),
  );
}

// ---------------------------------------------------------------------------
// Global `agent://human_help_needed` listener (singleton, Tauri only)
// ---------------------------------------------------------------------------

const humanHelpListener = createListenerSlot();

function ensureHumanHelpListener(): void {
  if (typeof onHumanHelpNeeded !== "function") return;
  subscribeOnce(
    humanHelpListener,
    "agent://human_help_needed",
    () =>
      onHumanHelpNeeded((event) => {
      const state = useKotobaStore.getState();
      const targetUrl = event?.url?.trim() ? event.url.trim() : null;
      if (targetUrl) {
        // Point the live browser at the gate page first, so opening the
        // pane immediately shows the page the user must act on. When no
        // tab exists yet this creates one for the gate URL.
        try {
          state.navigateBrowserTab(targetUrl);
        } catch {
          // Navigation is best-effort; the banner still opens the pane.
        }
      }
      // Open the Browser pane so the user sees the page right away.
      useKotobaStore.setState({
        pendingHumanHelp: event,
        browserOpen: true,
        openArtifactId: null,
        pdfOpen: false,
        lastRightPane: { type: "browser" },
      });
      }),
    // Older/back-compat ipc surfaces without human-help events stay silent.
    { silent: true },
  );
}

// ---------------------------------------------------------------------------
// Granular streaming selectors
//
// A streamed turn is replaced once per commit (~30fps). Any component that
// subscribes to the whole `streamingByConversation` record — or to the whole
// turn object — re-renders on every commit forever, even when it only needs
// to know "is this chat busy?". These hooks make the cheap questions cheap:
//
//   useIsConversationStreaming(id)  -> boolean (changes twice per turn)
//   useConversationStreamError(id)  -> string | null (changes on failure)
//   useConversationStreaming(id)    -> the turn, for the surface that renders
//                                      the live text and *should* repaint
//
// Home uses the first two so a streaming answer never re-renders the whole
// page (greeting, launcher strip, artifact folios, menus); only the live
// thread tail opts into the per-commit subscription.
// ---------------------------------------------------------------------------

/** `isStreaming` for one conversation, as a primitive (stable between turns). */
export function useIsConversationStreaming(conversationId: string | null): boolean {
  return useKotobaStore((s) =>
    conversationId ? Boolean(s.streamingByConversation[conversationId]?.isStreaming) : false,
  );
}

/** Human-facing error line for one conversation, or null. */
export function useConversationStreamError(conversationId: string | null): string | null {
  return useKotobaStore((s) =>
    conversationId ? (s.streamingByConversation[conversationId]?.error ?? null) : null,
  );
}

const EMPTY_QUEUED_FOLLOW_UPS: QueuedFollowUp[] = [];

/** Queued follow-up prompts for one conversation (stable empty array when none). */
export function useQueuedFollowUps(conversationId: string | null): QueuedFollowUp[] {
  return useKotobaStore((s) =>
    conversationId
      ? (s.queuedFollowUpsByConversation[conversationId] ?? EMPTY_QUEUED_FOLLOW_UPS)
      : EMPTY_QUEUED_FOLLOW_UPS,
  );
}

/**
 * The active conversation's turn object. This is the ONLY subscription that
 * changes per stream commit, so keep it in the smallest component that needs
 * the live text (the chat tail), never in a page-level component.
 */
export function useConversationStreaming(
  conversationId: string | null,
): StreamingState | undefined {
  return useKotobaStore((s) =>
    conversationId ? s.streamingByConversation[conversationId] : undefined,
  );
}
