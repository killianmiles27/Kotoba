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
  type Attachment,
  type SchedulerTaskDueEvent,
} from "./ipc";
import type {
  Artifact,
  ArtifactComment,
  ArtifactVersion,
  AsciiMode,
  Bootstrap,
  BrowserTab,
  ColorMode,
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
} from "./types";
import type { ThemeExtensionManifest } from "../theme/themeSchema";
import { parseCustomThemesJson } from "../theme/themeEngine";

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
  streamingByConversation: Record<string, StreamingState>;
  attachmentsByConversation: Record<string, Attachment[]>;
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

  // M5/M6: editable memory, MCP plugin hub, scheduled tasks, ASCII backdrop
  memories: MemoryItem[];
  mcpServers: McpServer[];
  mcpHealthById: Record<string, McpHealth>;
  scheduledTasks: ScheduledTask[];
  asciiMode: AsciiMode;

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
  setSidebarOpen: (open: boolean) => void;
  toggleSidebar: () => void;
  setActiveConversation: (id: string | null) => void;

  newConversation: (input?: CreateConversationInput) => Promise<Conversation>;
  patchConversation: (id: string, patch: UpdateConversationPatch) => Promise<void>;
  removeConversation: (id: string) => Promise<void>;
  newProject: (input: CreateProjectInput) => Promise<Project>;
  removeProject: (id: string) => Promise<void>;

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
  cancelStream: (conversationId: string) => Promise<void>;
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
  exportCurrentArtifact: (format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html", outputPath?: string | null) => Promise<ExportResult | null>;
  exportAndOpenCurrentArtifact: (format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html") => Promise<ExportResult | null>;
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

  setAsciiMode: (mode: AsciiMode) => Promise<void>;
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

export interface ToolCallRecord {
  tool_call_id: string;
  name: string;
  args_json: string;
  result_summary: string | null;
}

export interface StreamingState {
  text: string;
  thinking: string;
  toolCalls: ToolCallRecord[];
  isStreaming: boolean;
  error: string | null;
}

function asTheme(value: string | undefined): Theme {
  if (!value || value === "sumi" || value === "pc98" || value === "quiet") {
    return "apsis";
  }
  return value;
}

function asColorMode(value: string | undefined): ColorMode {
  return value === "light" ? "light" : "dark";
}

function asAsciiMode(value: string | undefined): AsciiMode {
  return value === "subtle" || value === "off" ? value : "on";
}

function asPreviewMode(value: string | undefined): PreviewMode {
  return value === "themed" ? "themed" : "true_paper";
}

const DEFAULT_BROWSER_URL = "about:blank";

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

function makeBrowserTab(url: string): BrowserTab {
  return { id: newBrowserTabId(), title: browserTabTitle(url), url };
}

export const useKotobaStore = create<KotobaState>((set, get) => ({
  bootstrap: null,
  loading: false,
  error: null,

  theme: "apsis",
  customThemes: [],
  colorMode: "dark",
  previewMode: "true_paper",
  sidebarOpen: true,
  activeConversationId: null,

  conversations: [],
  projects: [],
  artifacts: [],

  providers: [],
  models: [],
  messagesByConversation: {},
  streamingByConversation: {},
  attachmentsByConversation: {},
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
  asciiMode: "on",

  loadBootstrap: async () => {
    set({ loading: true, error: null });
    try {
      const bootstrap = await getAppBootstrap();
      const theme = asTheme(bootstrap.settings["theme"]);
      const customThemes = parseCustomThemesJson(bootstrap.settings["customThemes"]);
      const colorMode = asColorMode(bootstrap.settings["colorMode"]);
      const asciiMode = asAsciiMode(bootstrap.settings["asciiMode"]);
      const previewMode = asPreviewMode(bootstrap.settings["previewMode"]);
      const rawDefaultModelId = bootstrap.settings["defaultModelId"]?.trim();
      const savedDefaultModelId = rawDefaultModelId ? rawDefaultModelId : null;
      const savedDefaultValid =
        !!savedDefaultModelId &&
        bootstrap.models.some((m) => m.id === savedDefaultModelId && m.enabled);
      set({
        bootstrap,
        loading: false,
        theme,
        customThemes,
        colorMode,
        asciiMode,
        previewMode,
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
      // M5/M6 lists load best-effort so an older backend without those
      // commands does not block the workspace from opening.
      const [memoriesRes, mcpRes, tasksRes] = await Promise.allSettled([
        ipcListMemories(),
        ipcListMcpServers(),
        ipcListScheduledTasks(),
      ]);
      set({
        ...(memoriesRes.status === "fulfilled" ? { memories: memoriesRes.value } : {}),
        ...(mcpRes.status === "fulfilled" ? { mcpServers: mcpRes.value } : {}),
        ...(tasksRes.status === "fulfilled" ? { scheduledTasks: tasksRes.value } : {}),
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
    set({
      theme: asTheme(settings["theme"]),
      customThemes: parseCustomThemesJson(settings["customThemes"]),
      colorMode: asColorMode(settings["colorMode"]),
      asciiMode: asAsciiMode(settings["asciiMode"]),
      previewMode: asPreviewMode(settings["previewMode"]),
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
    if (patch.theme !== undefined || patch.colorMode !== undefined) set(patch);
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
    set({ customThemes: next, ...(shouldReset ? { theme: "apsis" } : {}) });
    persistSetting("customThemes", JSON.stringify(next));
    if (shouldReset) persistSetting("theme", "apsis");
  },

  setColorMode: (colorMode) => {
    if (get().colorMode !== colorMode) set({ colorMode });
    persistSetting("colorMode", colorMode);
    return Promise.resolve();
  },

  setAsciiMode: (mode) => {
    if (get().asciiMode !== mode) set({ asciiMode: mode });
    persistSetting("asciiMode", mode);
    return Promise.resolve();
  },

  setPreviewMode: (mode) => {
    if (get().previewMode !== mode) set({ previewMode: mode });
    persistSetting("previewMode", mode);
    return Promise.resolve();
  },

  setSidebarOpen: (sidebarOpen) => set({ sidebarOpen }),

  toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),

  setActiveConversation: (activeConversationId) => set({ activeConversationId }),

  newConversation: async (input) => {
    const conversation = await createConversation(input ?? {});
    set((s) => ({
      conversations: [conversation, ...s.conversations],
      activeConversationId: conversation.id,
    }));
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
    set((s) => ({
      conversations: s.conversations.filter((c) => c.id !== id),
      activeConversationId:
        s.activeConversationId === id ? null : s.activeConversationId,
    }));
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
    set((s) => ({
      providers: s.providers.filter((p) => p.id !== id),
      models: s.models.filter((m) => m.provider_id !== id),
    }));
  },

  syncProviderModels: async (providerId) => {
    const models = await validateAndSyncModels(providerId);
    set((s) => ({
      models: [...s.models.filter((m) => m.provider_id !== providerId), ...models],
    }));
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
    set((s) => ({
      models: s.models.map((m) => (m.id === modelId ? updated : m)),
    }));
  },

  bulkToggleModels: async (providerId, mode) => {
    const models = await bulkSetModelsEnabled(providerId, mode);
    set((s) => ({
      models: [...s.models.filter((m) => m.provider_id !== providerId), ...models],
    }));
  },

  loadMessages: async (conversationId) => {
    const messages = await listMessages(conversationId);
    set((s) => ({
      messagesByConversation: { ...s.messagesByConversation, [conversationId]: messages },
    }));
  },

  sendMessage: async (conversationId, content) => {
    set((s) => ({
      streamingByConversation: {
        ...s.streamingByConversation,
        [conversationId]: { text: "", thinking: "", toolCalls: [], isStreaming: true, error: null },
      },
    }));
    ensureStreamListener();
    ensureAgentUiListener();
    try {
      const result = await sendChatMessage({
        conversation_id: conversationId,
        content,
        model_id: get().selectedModelId ? get().models.find((m) => m.id === get().selectedModelId)?.model_id : null,
        effort: get().selectedEffort,
      });
      set((s) => ({
        messagesByConversation: {
          ...s.messagesByConversation,
          [conversationId]: [
            ...(s.messagesByConversation[conversationId] ?? []),
            result.user_message,
            result.assistant_message,
          ],
        },
      }));
    } catch (e) {
      set((s) => ({
        streamingByConversation: {
          ...s.streamingByConversation,
          [conversationId]: {
            text: "",
            thinking: "",
            toolCalls: [],
            isStreaming: false,
            error: e instanceof Error ? e.message : String(e),
          },
        },
      }));
    }
  },

  editAndResendMessage: async (conversationId, messageId, newContent) => {
    const trimmed = newContent.trim();
    if (!trimmed) return;
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    await ipcTruncateMessagesFrom(conversationId, messageId);
    await get().loadMessages(conversationId).catch(() => {});
    await get().sendMessage(conversationId, trimmed);
  },

  regenerateFromMessage: async (conversationId, assistantMessageId) => {
    if (get().streamingByConversation[conversationId]?.isStreaming) return;
    const msgs = get().messagesByConversation[conversationId] ?? [];
    const idx = msgs.findIndex((m) => m.id === assistantMessageId);
    if (idx === -1) return;
    let prompt: string | null = null;
    let promptId: string | null = null;
    for (let i = idx - 1; i >= 0; i -= 1) {
      if (msgs[i].role === "user") {
        prompt = msgs[i].content;
        promptId = msgs[i].id;
        break;
      }
    }
    if (!prompt?.trim() || !promptId) return;
    await ipcTruncateMessagesFrom(conversationId, promptId);
    await get().loadMessages(conversationId).catch(() => {});
    await get().sendMessage(conversationId, prompt.trim());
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
    await get().loadMessages(forked.id).catch(() => {});
    return forked;
  },

  cancelStream: async (conversationId) => {
    await cancelChatStream(conversationId);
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
      lastRightPane: id ? { type: "artifact", id } : s.lastRightPane,
    }));
    if (wasBrowserOpen) void hideBrowserWebview().catch(() => {});
  },

  reopenRightPane: () => {
    const s = get();
    const last = s.lastRightPane;
    if (last?.type === "artifact") {
      if (s.artifacts.some((a) => a.id === last.id)) {
        s.openArtifact(last.id);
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
    if (s.artifacts[0]) {
      s.openArtifact(s.artifacts[0].id);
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
        browserOpen: true,
        browserActiveTabId: activeId,
        lastRightPane: { type: "browser" },
        browserTabs: st.browserTabs.map((t) =>
          t.id === activeId ? { ...t, url: target, title: browserTabTitle(target) } : t,
        ),
      }));
      return;
    }
    set({ openArtifactId: null, browserOpen: true, lastRightPane: { type: "browser" } });
  },

  closeBrowserPane: () => {
    set({ browserOpen: false });
    void hideBrowserWebview().catch(() => {});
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
    set((s) => ({ artifacts: [artifact, ...s.artifacts], openArtifactId: artifact.id, browserOpen: false }));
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
}));

// ---------------------------------------------------------------------------
// Global `chat://stream` listener (singleton)
// ---------------------------------------------------------------------------

let streamUnsub: (() => void) | null = null;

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

function emptyStreamingState(): StreamingState {
  return { text: "", thinking: "", toolCalls: [], isStreaming: true, error: null };
}

function scheduleFrame(callback: () => void): () => void {
  if (typeof requestAnimationFrame === "function") {
    const frame = requestAnimationFrame(callback);
    return () => cancelAnimationFrame(frame);
  }
  const timer = setTimeout(callback, 16);
  return () => clearTimeout(timer);
}

function scheduleDeltaFlush(): void {
  if (cancelChatFrame) return;
  cancelChatFrame = scheduleFrame(() => {
    cancelChatFrame = null;
    flushPendingStreamDeltas();
  });
}

function flushPendingStreamDeltas(): void {
  cancelChatFrame?.();
  cancelChatFrame = null;
  if (pendingStreamDeltas.size === 0) return;
  const pending = new Map(pendingStreamDeltas);
  pendingStreamDeltas.clear();
  useKotobaStore.setState((state) => {
    const nextByConversation: Record<string, StreamingState> = { ...state.streamingByConversation };
    for (const [convId, buf] of pending) {
      if (!buf.text && !buf.thinking) continue;
      const prev = nextByConversation[convId] ?? emptyStreamingState();
      nextByConversation[convId] = {
        ...prev,
        text: prev.text + buf.text,
        thinking: prev.thinking + buf.thinking,
        isStreaming: true,
      };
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

function ensureStreamListener(): void {
  if (streamUnsub) return;
  void onChatStream((event: StreamEvent) => {
    const convId = event.conversation_id;
    if (event.type === "text_delta" || event.type === "thinking_delta") {
      let buf = pendingStreamDeltas.get(convId);
      if (!buf) {
        buf = { text: "", thinking: "" };
        pendingStreamDeltas.set(convId, buf);
      }
      if (event.type === "text_delta") buf.text += event.delta;
      else buf.thinking += event.delta;
      scheduleDeltaFlush();
      return;
    }
    // Ordering barrier: pending text/thinking must hit the store before
    // tool lifecycle / completion events are applied.
    flushPendingStreamDeltas();
    const { streamingByConversation } = useKotobaStore.getState();
    const prev: StreamingState = streamingByConversation[convId] ?? emptyStreamingState();
    let next: StreamingState = prev;
    switch (event.type) {
      case "tool_call_start": {
        const mapped = resolveToolActivity(event.name);
        useKotobaStore.setState({
          agentActivity: { active: true, label: mapped.label, targetKind: mapped.kind },
          browserAiStatus: mapped.kind === "browser" ? mapped.label : useKotobaStore.getState().browserAiStatus,
        });
        next = {
          ...prev,
          toolCalls: [
            ...prev.toolCalls,
            { tool_call_id: event.tool_call_id, name: event.name, args_json: event.args_json, result_summary: null },
          ],
        };
        break;
      }
      case "tool_call_end":
        next = {
          ...prev,
          toolCalls: prev.toolCalls.map((t) =>
            t.tool_call_id === event.tool_call_id ? { ...t, result_summary: event.result_summary } : t,
          ),
        };
        break;
      case "done": {
        next = { ...prev, isStreaming: false };
        const msgs = useKotobaStore.getState().messagesByConversation[convId] ?? [];
        const updatedMsgs = msgs.map((m) =>
          m.id === event.message_id
            ? {
                ...m,
                content: prev.text || m.content,
                thinking: prev.thinking || m.thinking,
                tool_calls_json:
                  prev.toolCalls.length > 0 ? JSON.stringify(prev.toolCalls) : m.tool_calls_json,
              }
            : m,
        );
        useKotobaStore.setState({
          agentActivity: { active: false, label: "", targetKind: null },
          browserAiStatus: null,
          messagesByConversation: {
            ...useKotobaStore.getState().messagesByConversation,
            [convId]: updatedMsgs,
          },
          streamingByConversation: { ...useKotobaStore.getState().streamingByConversation, [convId]: next },
        });
        return;
      }
      case "error":
        useKotobaStore.setState({
          agentActivity: { active: false, label: "", targetKind: null },
          browserAiStatus: null,
        });
        next = { ...prev, isStreaming: false, error: event.error };
        break;
    }
    useKotobaStore.setState({
      streamingByConversation: { ...useKotobaStore.getState().streamingByConversation, [convId]: next },
    });
  }).then((unsub) => {
    streamUnsub = unsub;
  });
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

let docStreamUnsub: (() => void) | null = null;

function ensureDocStreamListener(): void {
  if (docStreamUnsub) return;
  void onDocStream((event: DocStreamEvent) => {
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
  }).then((unsub) => {
    docStreamUnsub = unsub;
  });
}

// ---------------------------------------------------------------------------
// Global `scheduler://task_due` listener (singleton, Tauri only)
// ---------------------------------------------------------------------------

let schedulerUnsub: (() => void) | null = null;

function ensureSchedulerListener(): void {
  if (schedulerUnsub) return;
  if (typeof onSchedulerTaskDue !== "function") return;
  try {
    void onSchedulerTaskDue((event: SchedulerTaskDueEvent) => {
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
    })
      .then((unsub) => {
        schedulerUnsub = unsub;
      })
      .catch(() => {});
  } catch {
    // Older/back-compat ipc surface without scheduler events: stay silent.
  }
}

// ---------------------------------------------------------------------------
// Global `agent://ui` listener (live split-pane artifact & browser updates)
// ---------------------------------------------------------------------------

let agentUiUnsub: (() => void) | null = null;

function ensureAgentUiListener(): void {
  if (agentUiUnsub) return;
  void onAgentUi((event: AgentUiEvent) => {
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
    }
  }).then((unsub) => {
    agentUiUnsub = unsub;
  });
}
