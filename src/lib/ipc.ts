/**
 * Typed wrappers around Tauri IPC (`@tauri-apps/api/core`).
 *
 * When the app runs inside Tauri, calls go through `invoke()`. When it runs
 * in a plain browser (Vite dev mode without the Rust backend), every call
 * falls back to a small in-memory mock so the UI can be developed and
 * snapshotted without a backend.
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  AddProviderInput,
  Artifact,
  ArtifactComment,
  ArtifactVersion,
  Bootstrap,
  Conversation,
  CreateArtifactInput,
  CreateConversationInput,
  CreateProjectInput,
  CreateScheduledTaskInput,
  DocOutlineSection,
  DocStreamEvent,
  ExportResult,
  LocalProviderProbe,
  McpHealth,
  McpServer,
  MemoryItem,
  Message,
  PageSnapshot,
  Model,
  Project,
  Provider,
  ScheduledTask,
  SearchHit,
  SendMessageInput,
  SendMessageResult,
  StreamEvent,
  UpdateArtifactInput,
  UpdateConversationPatch,
  UpsertMcpServerInput,
  CreateSkillInput,
  UpdateSkillInput,
  Skill,
  UsageSummary,
  MountMode,
  PdfDocumentState,
  MuseAuthStatus,
  HumanHelpRequest,
  UpdateInfo,
  LocalAiProgressEvent,
  LocalAiStatus,
} from "./types";

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown };

function isTauri(): boolean {
  return typeof window !== "undefined" && (window as TauriWindow).__TAURI_INTERNALS__ !== undefined;
}

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return tauriInvoke<T>(cmd, args);
}

// ---------------------------------------------------------------------------
// In-memory fallback (browser / QA preview only — never used in Tauri)
// ---------------------------------------------------------------------------

const MOCK_NOW = new Date().toISOString();
const mockConversations: Conversation[] = [
  {
    id: "mock-conv-1",
    title: "Welcome to Kotoba",
    project_id: null,
    pinned: true,
    model_id: null,
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
];
const mockProjects: Project[] = [
  {
    id: "mock-proj-1",
    name: "Getting started",
    path: null,
    color: "#E06C4A",
    mount_mode: "read_only",
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
];
const mockSkills: Skill[] = [];
const mockUsage: UsageSummary = {
  total_input_tokens: 0,
  total_output_tokens: 0,
  total_calls: 0,
  estimated_cost_usd: 0,
};
const mockArtifacts: Artifact[] = [
  {
    id: "mock-art-1",
    conversation_id: "mock-conv-1",
    project_id: null,
    kind: "doc",
    title: "Welcome document",
    content_json: "{}",
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
];
let mockSettings: Record<string, string> = { theme: "sumi", colorMode: "dark", asciiMode: "subtle" };
const mockSecrets = new Set<string>();
// M2 browser-fallback state (never used inside Tauri)
const mockVersions = new Map<string, ArtifactVersion[]>();
const mockComments = new Map<string, ArtifactComment[]>();
// M5/M6 browser-fallback state (never used inside Tauri)
const mockMemories: MemoryItem[] = [
  {
    id: "mock-memory-1",
    content: "Prefers concise APA-style summaries with bulleted takeaways",
    category: "preferences",
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
  {
    id: "mock-memory-2",
    content: "Works on Windows desktop with Rust and TypeScript",
    category: "environment",
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
];
const mockMcpServers: McpServer[] = [
  {
    id: "mock-mcp-filesystem",
    name: "Filesystem",
    description: "Access local files and folders with the agent",
    command: "npx",
    args_json: '["-y","@modelcontextprotocol/server-filesystem"]',
    env_json: "{}",
    enabled: true,
    created_at: MOCK_NOW,
  },
  {
    id: "mock-mcp-web-search",
    name: "Web Search",
    description: "Search the web and fetch live results",
    command: "npx",
    args_json: '["-y","@modelcontextprotocol/server-brave-search"]',
    env_json: "{}",
    enabled: true,
    created_at: MOCK_NOW,
  },
];
const mockScheduledTasks: ScheduledTask[] = [
  {
    id: "mock-task-morning-briefing",
    name: "Morning AI Research Briefing",
    prompt: "Research the top AI news from the last 24 hours and create a concise 1-page briefing document with bulleted takeaways.",
    schedule_label: "Every weekday at 8:00 AM",
    cron_expr: "0 8 * * 1-5",
    enabled: true,
    last_run_at: null,
    created_at: MOCK_NOW,
  },
];

// File-attachment browser-fallback state (never used inside Tauri)
const mockAttachments = new Map<string, Attachment[]>();

// Wave 1 browser-fallback state: providers / models / messages (never used in Tauri)
const mockProviders: Provider[] = [];
const mockModels: Model[] = [];
const mockMessages = new Map<string, Message[]>();

/** Browser-preview model row for the built-in Local AI (see `local_ai` below). */
const MOCK_LOCAL_AI_MODEL: Model = {
  id: "local-ai-model",
  provider_id: "local-ai",
  model_id: "local-ai",
  display_name: "Local AI",
  context_window: 32768,
  capabilities: "chat",
  enabled: true,
  is_recommended: true,
};

function base64ByteSize(base64Data: string): number {
  const raw = base64Data.includes(",") ? base64Data.slice(base64Data.indexOf(",") + 1) : base64Data;
  const clean = raw.replace(/\s/g, "");
  if (!clean) return 0;
  const padding = clean.endsWith("==") ? 2 : clean.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((clean.length * 3) / 4) - padding);
}

function tryDecodeTextPreview(base64Data: string): string {
  try {
    if (typeof atob !== "function") return "";
    const raw = base64Data.includes(",") ? base64Data.slice(base64Data.indexOf(",") + 1) : base64Data;
    return atob(raw);
  } catch {
    return "";
  }
}

function uid(): string {
  return `mock-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

// ---------------------------------------------------------------------------
// Public API (mirrors the Rust `commands` module one-to-one)
// ---------------------------------------------------------------------------

export async function getAppBootstrap(): Promise<Bootstrap> {
  if (!isTauri()) {
    return {
      providers: [],
      models: [],
      projects: [...mockProjects],
      conversations: [...mockConversations],
      artifacts: [...mockArtifacts],
      settings: { ...mockSettings },
    };
  }
  return invoke<Bootstrap>("get_app_bootstrap");
}

export async function listConversations(): Promise<Conversation[]> {
  if (!isTauri()) return [...mockConversations];
  return invoke<Conversation[]>("list_conversations");
}

export async function createConversation(input: CreateConversationInput): Promise<Conversation> {
  if (!isTauri()) {
    const conv: Conversation = {
      id: uid(),
      title: input.title?.trim() ? input.title.trim() : "New chat",
      project_id: input.project_id ?? null,
      pinned: false,
      model_id: input.model_id ?? null,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    mockConversations.unshift(conv);
    return conv;
  }
  return invoke<Conversation>("create_conversation", { input });
}

export async function updateConversation(id: string, patch: UpdateConversationPatch): Promise<Conversation> {
  if (!isTauri()) {
    const idx = mockConversations.findIndex((c) => c.id === id);
    if (idx === -1) throw new Error(`conversation not found: ${id}`);
    const current = mockConversations[idx];
    const updated: Conversation = {
      ...current,
      ...(patch.title != null ? { title: patch.title } : {}),
      ...(patch.pinned != null ? { pinned: patch.pinned } : {}),
      updated_at: new Date().toISOString(),
    };
    mockConversations[idx] = updated;
    return updated;
  }
  return invoke<Conversation>("update_conversation", { id, patch });
}

export async function deleteConversation(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockConversations.findIndex((c) => c.id === id);
    if (idx !== -1) mockConversations.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_conversation", { id });
}

export async function listProjects(): Promise<Project[]> {
  if (!isTauri()) return [...mockProjects];
  return invoke<Project[]>("list_projects");
}

export async function createProject(input: CreateProjectInput): Promise<Project> {
  if (!isTauri()) {
    const project: Project = {
      id: uid(),
      name: input.name.trim(),
      path: input.path ?? null,
      color: input.color ?? null,
      mount_mode: "read_only",
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    mockProjects.unshift(project);
    return project;
  }
  return invoke<Project>("create_project", { input });
}

// ---------------------------------------------------------------------------
// Folder picker / mount mode / skills / usage (frontend-workflows contract)
// ---------------------------------------------------------------------------

export async function pickLocalFolder(): Promise<string | null> {
  if (!isTauri()) {
    return null;
  }
  const result = await invoke<string | null>("pick_local_folder");
  return result ?? null;
}

export async function pickLocalPdf(): Promise<string | null> {
  if (!isTauri()) {
    return null;
  }
  const result = await invoke<string | null>("pick_local_pdf");
  return result ?? null;
}

export async function readLocalPdf(path: string): Promise<PdfDocumentState> {
  if (!isTauri()) throw new Error("PDF reading requires the desktop backend");
  return invoke<PdfDocumentState>("read_local_pdf", { path });
}

export async function checkMuseCodeAuth(): Promise<MuseAuthStatus> {
  if (!isTauri()) {
    return { available: false, path: null, reason: "Desktop backend required" };
  }
  return invoke<MuseAuthStatus>("check_muse_code_auth");
}

export async function setProjectMountMode(
  projectId: string,
  mountMode: MountMode,
): Promise<Project> {
  if (!isTauri()) {
    const idx = mockProjects.findIndex((p) => p.id === projectId);
    if (idx === -1) throw new Error(`project not found: ${projectId}`);
    const updated: Project = {
      ...mockProjects[idx],
      mount_mode: mountMode,
      updated_at: new Date().toISOString(),
    };
    mockProjects[idx] = updated;
    return { ...updated };
  }
  return invoke<Project>("set_project_mount_mode", { projectId, mountMode });
}

export async function listSkills(): Promise<Skill[]> {
  if (!isTauri()) return [...mockSkills];
  return invoke<Skill[]>("list_skills");
}

export async function createSkill(input: CreateSkillInput): Promise<Skill> {
  if (!isTauri()) {
    const slug = input.slug.trim();
    if (!input.name.trim()) throw new Error("skill name must not be empty");
    if (!slug) throw new Error("skill slug must not be empty");
    if (mockSkills.some((s) => s.slug === slug)) throw new Error(`skill slug already exists: ${slug}`);
    const now = new Date().toISOString();
    const skill: Skill = {
      id: uid(),
      name: input.name.trim(),
      slug,
      description: input.description ?? "",
      instructions: input.instructions ?? "",
      enabled: true,
      created_at: now,
      updated_at: now,
    };
    mockSkills.unshift(skill);
    return { ...skill };
  }
  return invoke<Skill>("create_skill", input as unknown as Record<string, unknown>);
}

export async function updateSkill(input: UpdateSkillInput): Promise<Skill> {
  if (!isTauri()) {
    const idx = mockSkills.findIndex((s) => s.id === input.id);
    if (idx === -1) throw new Error(`skill not found: ${input.id}`);
    const nextSlug = input.slug != null ? input.slug.trim() : null;
    if (nextSlug != null) {
      if (!nextSlug) throw new Error("skill slug must not be empty");
      if (mockSkills.some((s) => s.id !== input.id && s.slug === nextSlug)) {
        throw new Error(`skill slug already exists: ${nextSlug}`);
      }
    }
    const updated: Skill = {
      ...mockSkills[idx],
      ...(input.name != null ? { name: input.name.trim() } : {}),
      ...(nextSlug != null ? { slug: nextSlug } : {}),
      ...(input.description != null ? { description: input.description } : {}),
      ...(input.instructions != null ? { instructions: input.instructions } : {}),
      ...(input.enabled != null ? { enabled: input.enabled } : {}),
      updated_at: new Date().toISOString(),
    };
    mockSkills[idx] = updated;
    return { ...updated };
  }
  return invoke<Skill>("update_skill", input as unknown as Record<string, unknown>);
}

export async function deleteSkill(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockSkills.findIndex((s) => s.id === id);
    if (idx !== -1) mockSkills.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_skill", { id });
}

export async function getUsageSummary(conversationId?: string): Promise<UsageSummary> {
  if (!isTauri()) {
    return { ...mockUsage };
  }
  return invoke<UsageSummary>("get_usage_summary", {
    conversationId: conversationId ?? null,
  });
}

export async function deleteProject(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockProjects.findIndex((p) => p.id === id);
    if (idx !== -1) mockProjects.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_project", { id });
}

export async function listArtifacts(): Promise<Artifact[]> {
  if (!isTauri()) return [...mockArtifacts];
  return invoke<Artifact[]>("list_artifacts");
}

export async function getSettings(): Promise<Record<string, string>> {
  if (!isTauri()) return { ...mockSettings };
  return invoke<Record<string, string>>("get_settings");
}

export async function setSetting(key: string, value: string): Promise<void> {
  if (!isTauri()) {
    mockSettings[key] = value;
    return;
  }
  return invoke<void>("set_setting", { key, value });
}

export async function saveSecret(key: string, value: string): Promise<void> {
  if (!isTauri()) {
    if (value) mockSecrets.add(key);
    return;
  }
  return invoke<void>("save_secret", { key, value });
}

export async function hasSecret(key: string): Promise<boolean> {
  if (!isTauri()) return mockSecrets.has(key);
  return invoke<boolean>("has_secret", { key });
}

export async function deleteSecret(key: string): Promise<void> {
  if (!isTauri()) {
    mockSecrets.delete(key);
    return;
  }
  return invoke<void>("delete_secret", { key });
}

// ---------------------------------------------------------------------------
// M1: Providers / Chat / Search
// ---------------------------------------------------------------------------

export async function detectLocalProviders(): Promise<LocalProviderProbe> {
  if (!isTauri()) {
    return {
      ollama_detected: false,
      ollama_url: "http://127.0.0.1:11434",
      ollama_models: 0,
      strata_detected: false,
      strata_url: "http://127.0.0.1:8000",
    };
  }
  return invoke<LocalProviderProbe>("detect_local_providers");
}

export async function listProviders(): Promise<Provider[]> {
  if (!isTauri()) return [];
  return invoke<Provider[]>("list_providers");
}

export async function addProvider(input: AddProviderInput): Promise<Provider> {
  if (!isTauri()) throw new Error("providers require the desktop backend");
  return invoke<Provider>("add_provider", { input });
}

export interface UpdateProviderInput {
  id: string;
  name: string;
  base_url?: string | null;
  api_key?: string | null;
}

export async function updateProvider(input: UpdateProviderInput): Promise<Provider> {
  if (!isTauri()) {
    const idx = mockProviders.findIndex((p) => p.id === input.id);
    const now = new Date().toISOString();
    const updated: Provider = {
      ...(idx >= 0 ? mockProviders[idx] : {
        id: input.id,
        name: input.name,
        kind: "manual",
        base_url: input.base_url ?? null,
        enabled: true,
        created_at: now,
        updated_at: now,
      }),
      name: input.name,
      base_url: input.base_url ?? (idx >= 0 ? mockProviders[idx].base_url : null),
      updated_at: now,
    };
    if (idx >= 0) mockProviders[idx] = updated;
    else mockProviders.push(updated);
    return { ...updated };
  }
  return invoke<Provider>("update_provider", { input });
}

export async function deleteProvider(id: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("delete_provider", { id });
}

export async function validateAndSyncModels(provider_id: string): Promise<Model[]> {
  if (!isTauri()) {
    // Browser preview: let the built-in Local AI show a real, selectable model
    // once the mock setup finishes. Every other provider stays empty offline.
    if (provider_id === "local-ai") {
      if (!mockModels.some((m) => m.provider_id === "local-ai")) {
        mockModels.push({ ...MOCK_LOCAL_AI_MODEL });
      }
      return mockModels.filter((m) => m.provider_id === "local-ai").map((m) => ({ ...m }));
    }
    return [];
  }
  return invoke<Model[]>("validate_and_sync_models", { providerId: provider_id });
}

export async function setModelEnabled(model_id: string, enabled: boolean): Promise<Model> {
  if (!isTauri()) throw new Error("models require the desktop backend");
  return invoke<Model>("set_model_enabled", { modelId: model_id, enabled });
}

export async function bulkSetModelsEnabled(
  provider_id: string,
  mode: "all" | "none" | "recommended",
): Promise<Model[]> {
  if (!isTauri()) {
    const rows = mockModels.filter((m) => m.provider_id === provider_id);
    for (const row of rows) row.enabled = mode !== "none";
    return rows.map((m) => ({ ...m }));
  }
  return invoke<Model[]>("bulk_set_models_enabled", { providerId: provider_id, mode });
}

export async function addManualModel(
  providerId: string,
  modelId: string,
  displayName: string,
): Promise<Model> {
  if (!isTauri()) {
    const model: Model = {
      id: uid(),
      provider_id: providerId,
      model_id: modelId,
      display_name: displayName,
      context_window: null,
      capabilities: "",
      enabled: true,
      is_recommended: false,
    };
    mockModels.push(model);
    return { ...model };
  }
  return invoke<Model>("add_manual_model", {
    providerId,
    modelId,
    displayName,
  });
}

export async function startChatgptOauth(provider_name: string): Promise<Provider> {
  if (!isTauri()) throw new Error("oauth requires the desktop backend");
  return invoke<Provider>("start_chatgpt_oauth", { providerName: provider_name });
}

export async function startMistralVibeLogin(provider_name: string): Promise<Provider> {
  if (!isTauri()) {
    return {
      id: uid(),
      name: provider_name || "Mistral Vibe",
      kind: "mistral_vibe",
      base_url: "https://api.mistral.ai/v1",
      enabled: true,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
  }
  return invoke<Provider>("start_mistral_vibe_login", { providerName: provider_name });
}

export async function listMessages(conversation_id: string): Promise<Message[]> {
  if (!isTauri()) return [...(mockMessages.get(conversation_id) ?? [])];
  return invoke<Message[]>("list_messages", { conversationId: conversation_id });
}

/**
 * Delete messages from `messageId` onward (inclusive) in the conversation.
 * Returns the number of rows deleted. Browser fallback truncates the
 * in-memory mock list so edit/regenerate UI can be exercised offline.
 */
export async function truncateMessagesFrom(
  conversationId: string,
  messageId: string,
): Promise<number> {
  if (!isTauri()) {
    const list = mockMessages.get(conversationId) ?? [];
    const idx = list.findIndex((m) => m.id === messageId);
    if (idx === -1) return 0;
    const removed = list.length - idx;
    mockMessages.set(conversationId, list.slice(0, idx));
    return removed;
  }
  return invoke<number>("truncate_messages_from", {
    conversationId,
    messageId,
  });
}

/**
 * Copy real message rows up to (and including) `upToMessageId` into a new
 * conversation and return it. Browser fallback copies the in-memory mock
 * list so fork UI can be exercised offline.
 */
export async function forkConversationFrom(
  conversationId: string,
  upToMessageId: string,
): Promise<Conversation> {
  if (!isTauri()) {
    const list = mockMessages.get(conversationId) ?? [];
    const idx = list.findIndex((m) => m.id === upToMessageId);
    const slice = idx === -1 ? [...list] : list.slice(0, idx + 1);
    const now = new Date().toISOString();
    const fork: Conversation = {
      id: uid(),
      title: "Fork",
      project_id: null,
      pinned: false,
      model_id: null,
      created_at: now,
      updated_at: now,
    };
    mockConversations.unshift(fork);
    mockMessages.set(
      fork.id,
      slice.map((m) => ({ ...m, id: uid(), conversation_id: fork.id })),
    );
    return { ...fork };
  }
  return invoke<Conversation>("fork_conversation_from", {
    conversationId,
    upToMessageId,
  });
}

export async function sendChatMessage(input: SendMessageInput): Promise<SendMessageResult> {
  if (!isTauri()) throw new Error("chat requires the desktop backend");
  return invoke<SendMessageResult>("send_chat_message", { input });
}

export async function cancelChatStream(conversation_id: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("cancel_chat_stream", { conversationId: conversation_id });
}

export async function searchWorkspace(query: string): Promise<SearchHit[]> {
  if (!isTauri()) return [];
  return invoke<SearchHit[]>("search_workspace", { query });
}

// ---------------------------------------------------------------------------
// Live-browser human-help handoff + stable in-app updater
// ---------------------------------------------------------------------------

/**
 * Resolve a pending live-browser human-help handoff. Browser fallback is a
 * no-op so the banner can be exercised without a backend.
 */
export async function resolveHumanHelp(
  id: string,
  resumed: boolean,
  note?: string,
): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("resolve_human_help", { id, resumed, note: note ?? null });
}

/**
 * Subscribe to `agent://human_help_needed` events. Returns an unsubscribe
 * function. In browser fallback mode this is a no-op.
 */
export async function onHumanHelpNeeded(
  cb: (ev: HumanHelpRequest) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<HumanHelpRequest>(
    "agent://human_help_needed",
    (e) => cb(e.payload),
  );
  return unlisten;
}

/**
 * Check GitHub Releases for a newer stable Kotoba build. Browser fallback
 * reports no update so previews never prompt for one.
 */
export async function checkForUpdate(): Promise<UpdateInfo> {
  if (!isTauri()) {
    return {
      current_version: "0.0.0",
      latest_version: "0.0.0",
      update_available: false,
      release_notes: "",
      release_url: "",
      download_url: null,
      asset_name: null,
      published_at: null,
    };
  }
  return invoke<UpdateInfo>("check_for_update");
}

/**
 * Download the selected installer asset and launch it. Browser fallback is a
 * no-op that returns a mock confirmation.
 */
export interface UpdateProgressEvent {
  percent: number;
  downloaded_bytes: number;
  total_bytes: number;
  status: string;
}

export async function onUpdateProgress(
  handler: (event: UpdateProgressEvent) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<UpdateProgressEvent>("update://progress", (e) => {
    if (e.payload) handler(e.payload);
  });
}

export async function installUpdate(downloadUrl: string, assetName: string): Promise<string> {
  if (!isTauri()) return "Browser preview — no installer available";
  return invoke<string>("install_update", { downloadUrl, assetName });
}

/**
 * Subscribe to `chat://stream` events. Returns an unsubscribe function.
 * In browser fallback mode this is a no-op that returns an empty unsub.
 */
export async function onChatStream(
  cb: (event: StreamEvent) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<StreamEvent>("chat://stream", (e) => cb(e.payload));
  return unlisten;
}

// ---------------------------------------------------------------------------
// Autonomy approvals
// ---------------------------------------------------------------------------

/** Payload emitted on `agent://approval_needed` by the Rust agent loop. */
export interface ToolApprovalNeededEvent {
  request_id: string;
  tool_name: string;
  summary: string;
  args_preview: string;
}

/**
 * Respond to a pending tool approval. Browser fallback is a no-op so the
 * approval modal can mount without a backend.
 */
export async function respondToolApproval(
  requestId: string,
  approved: boolean,
): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("respond_tool_approval", { requestId, approved });
}

/**
 * Subscribe to `agent://approval_needed` events. Returns an unsubscribe
 * function. In browser fallback mode this is a no-op.
 */
export async function onToolApprovalNeeded(
  cb: (ev: {
    request_id: string;
    tool_name: string;
    summary: string;
    args_preview: string;
  }) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<ToolApprovalNeededEvent>(
    "agent://approval_needed",
    (e) => cb(e.payload),
  );
  return unlisten;
}
// ---------------------------------------------------------------------------
// M2: Artifacts CRUD / versions / comments / export / doc co-editing
// ---------------------------------------------------------------------------

export async function createArtifact(input: CreateArtifactInput): Promise<Artifact> {
  if (!isTauri()) {
    const artifact: Artifact = {
      id: uid(),
      conversation_id: input.conversation_id ?? null,
      project_id: input.project_id ?? null,
      kind: input.kind,
      title: input.title.trim() || "Untitled document",
      content_json: input.content_json ?? "{}",
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    mockArtifacts.unshift(artifact);
    mockVersions.set(artifact.id, [{ id: uid(), artifact_id: artifact.id, version: 1, content_json: artifact.content_json, created_at: artifact.created_at }]);
    mockComments.set(artifact.id, []);
    return artifact;
  }
  return invoke<Artifact>("create_artifact", { input });
}

export async function getArtifact(id: string): Promise<Artifact> {
  if (!isTauri()) {
    const found = mockArtifacts.find((a) => a.id === id);
    if (!found) throw new Error(`artifact not found: ${id}`);
    return { ...found };
  }
  return invoke<Artifact>("get_artifact", { id });
}

export async function updateArtifact(id: string, patch: UpdateArtifactInput): Promise<Artifact> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === id);
    if (idx === -1) throw new Error(`artifact not found: ${id}`);
    const current = mockArtifacts[idx];
    const updated: Artifact = {
      ...current,
      ...(patch.title != null && patch.title.trim() ? { title: patch.title } : {}),
      ...(patch.content_json != null && patch.content_json.trim() ? { content_json: patch.content_json } : {}),
      updated_at: new Date().toISOString(),
    };
    mockArtifacts[idx] = updated;
    if (patch.save_version) {
      const list = mockVersions.get(id) ?? [];
      list.unshift({ id: uid(), artifact_id: id, version: list.length + 1, content_json: updated.content_json, created_at: updated.updated_at });
      mockVersions.set(id, list);
    }
    return updated;
  }
  return invoke<Artifact>("update_artifact", {
    id,
    title: patch.title ?? null,
    contentJson: patch.content_json ?? null,
    saveVersion: patch.save_version ?? false,
  });
}

// Alias matching the Rust `update_artifact` command name.
export async function updateArtifactCmd(id: string, patch: UpdateArtifactInput): Promise<Artifact> {
  return updateArtifact(id, patch);
}
export async function duplicateArtifact(id: string): Promise<Artifact> {
  if (!isTauri()) {
    const found = mockArtifacts.find((a) => a.id === id);
    if (!found) throw new Error(`artifact not found: ${id}`);
    const copy: Artifact = { ...found, id: uid(), title: `${found.title} (Copy)`, created_at: new Date().toISOString(), updated_at: new Date().toISOString() };
    mockArtifacts.unshift(copy);
    mockVersions.set(copy.id, [{ id: uid(), artifact_id: copy.id, version: 1, content_json: copy.content_json, created_at: copy.created_at }]);
    mockComments.set(copy.id, []);
    return copy;
  }
  return invoke<Artifact>("duplicate_artifact", { id });
}

export async function deleteArtifact(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === id);
    if (idx !== -1) mockArtifacts.splice(idx, 1);
    mockVersions.delete(id);
    mockComments.delete(id);
    return;
  }
  return invoke<void>("delete_artifact", { id });
}

export async function listArtifactVersions(artifact_id: string): Promise<ArtifactVersion[]> {
  if (!isTauri()) return [...(mockVersions.get(artifact_id) ?? [])];
  return invoke<ArtifactVersion[]>("list_artifact_versions", { artifactId: artifact_id });
}

export async function restoreArtifactVersion(artifact_id: string, version_id: string): Promise<Artifact> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === artifact_id);
    if (idx === -1) throw new Error(`artifact not found: ${artifact_id}`);
    const version = (mockVersions.get(artifact_id) ?? []).find((v) => v.id === version_id);
    if (!version) throw new Error(`artifact version not found: ${version_id}`);
    const updated = { ...mockArtifacts[idx], content_json: version.content_json, updated_at: new Date().toISOString() };
    mockArtifacts[idx] = updated;
    return updated;
  }
  return invoke<Artifact>("restore_artifact_version", {
    artifactId: artifact_id,
    versionId: version_id,
  });
}
export async function listArtifactComments(artifact_id: string): Promise<ArtifactComment[]> {
  if (!isTauri()) return [...(mockComments.get(artifact_id) ?? [])];
  return invoke<ArtifactComment[]>("list_artifact_comments", { artifactId: artifact_id });
}

export async function addArtifactComment(artifact_id: string, anchor_text: string, body: string, author?: string | null): Promise<ArtifactComment> {
  if (!isTauri()) {
    const comment: ArtifactComment = { id: uid(), artifact_id, anchor_text, body, author: author?.trim() ? author.trim() : "You", resolved: false, created_at: new Date().toISOString() };
    const list = mockComments.get(artifact_id) ?? [];
    list.push(comment);
    mockComments.set(artifact_id, list);
    return comment;
  }
  return invoke<ArtifactComment>("add_artifact_comment", {
    artifactId: artifact_id,
    anchorText: anchor_text,
    body,
    author: author ?? null,
  });
}

export async function resolveArtifactComment(comment_id: string, resolved: boolean): Promise<ArtifactComment> {
  if (!isTauri()) {
    for (const list of mockComments.values()) {
      const found = list.find((c) => c.id === comment_id);
      if (found) { found.resolved = resolved; return { ...found }; }
    }
    throw new Error(`comment not found: ${comment_id}`);
  }
  return invoke<ArtifactComment>("resolve_artifact_comment", { commentId: comment_id, resolved });
}

export async function deleteArtifactComment(comment_id: string): Promise<void> {
  if (!isTauri()) {
    for (const [key, list] of mockComments.entries()) {
      mockComments.set(key, list.filter((c) => c.id !== comment_id));
    }
    return;
  }
  return invoke<void>("delete_artifact_comment", { commentId: comment_id });
}
export type ExportFormat = "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf";

export async function exportArtifact(artifact_id: string, format: ExportFormat, output_path?: string | null): Promise<ExportResult> {
  if (!isTauri()) {
    return { path: `mock-export/${artifact_id}.${format}`, format, bytes_written: 0, engine: "mock-browser-fallback" };
  }
  return invoke<ExportResult>("export_artifact", {
    artifactId: artifact_id,
    format,
    outputPath: output_path ?? null,
  });
}

export async function exportAndOpenArtifact(id: string, format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf"): Promise<ExportResult> {
  if (!isTauri()) {
    return { path: `mock-export/${id}.${format}`, format, bytes_written: 0, engine: "mock-browser-fallback" };
  }
  return invoke<ExportResult>("export_and_open_artifact", { id, format });
}

export async function openPathInDefaultApp(path: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("open_path_in_default_app", { path });
}

export async function streamDocDraft(artifact_id: string, prompt: string): Promise<void> {
  if (!isTauri()) throw new Error("doc streaming requires the desktop backend");
  return invoke<void>("stream_doc_draft", { artifactId: artifact_id, prompt });
}

/**
 * Subscribe to `doc://stream` events. Returns an unsubscribe function.
 * In browser fallback mode this is a no-op that returns an empty unsub.
 */
export async function onDocStream(cb: (event: DocStreamEvent) => void): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<DocStreamEvent>("doc://stream", (e) => cb(e.payload));
  return unlisten;
}

export type { DocOutlineSection };

// ---------------------------------------------------------------------------
// M4: Watchable in-app browser + reader fetch
// ---------------------------------------------------------------------------

/**
 * Open (or navigate) the native child WebView at the given pane bounds
 * (logical CSS pixels). Returns the normalized URL.
 */
export async function browserOpen(url: string, x: number, y: number, width: number, height: number): Promise<string> {
  if (!isTauri()) return url;
  return invoke<string>("browser_open", { url, x, y, width, height });
}

/** Sync the child WebView bounds to the React right-pane viewport. */
export async function browserSetBounds(x: number, y: number, width: number, height: number): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("browser_set_bounds", { x, y, width, height });
}

/** Navigate the existing browser WebView without touching its bounds. */
export async function browserNavigate(url: string): Promise<string> {
  if (!isTauri()) return url;
  return invoke<string>("browser_navigate", { url });
}

/** Evaluate JavaScript inside the browser WebView. */
export async function browserEval(script: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("browser_eval", { script });
}

/** Hide the native child WebView (so React modals are not covered). */
export async function browserHide(): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("browser_hide");
}

/** Close (destroy) the native child WebView. */
export async function browserClose(): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("browser_close");
}

/**
 * Reader fetch: extract title, excerpt, and top links from a page.
 * In browser fallback mode only the deterministic offline demo page is
 * answered; other URLs return an empty snapshot.
 */
export async function browserFetchMarkdown(url: string): Promise<PageSnapshot> {
  if (!isTauri()) {
    if (url === "kotoba://demo/sleep-study") {
      return {
        url,
        title: "Sleep Study — Kotoba Demo",
        excerpt: "Sleep duration strongly predicts next-day recall.",
        links: [
          { text: "Sleep Facts", href: "kotoba://demo/sleep-study#facts" },
          { text: "Recall by Duration", href: "kotoba://demo/sleep-study#chart" },
        ],
      };
    }
    return { url, title: url, excerpt: "", links: [] };
  }
  return invoke<PageSnapshot>("browser_fetch_markdown", { url });
}

// ---------------------------------------------------------------------------
// M5/M6: editable memories, MCP plugin hub, scheduled tasks, STT
// ---------------------------------------------------------------------------

export async function listMemories(): Promise<MemoryItem[]> {
  if (!isTauri()) return [...mockMemories];
  return invoke<MemoryItem[]>("list_memories");
}

export async function addMemory(content: string, category: string | null | undefined = "general"): Promise<MemoryItem> {
  if (!isTauri()) {
    const memory: MemoryItem = {
      id: uid(),
      content: content.trim(),
      category: category?.trim() ? category.trim() : "general",
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    if (!memory.content) throw new Error("memory content must not be empty");
    mockMemories.unshift(memory);
    return memory;
  }
  return invoke<MemoryItem>("add_memory", { content, category: category ?? "general" });
}

export async function updateMemory(id: string, content: string, category: string | null | undefined = "general"): Promise<MemoryItem> {
  if (!isTauri()) {
    const idx = mockMemories.findIndex((m) => m.id === id);
    if (idx === -1) throw new Error(`memory not found: ${id}`);
    if (!content.trim()) throw new Error("memory content must not be empty");
    const updated: MemoryItem = {
      ...mockMemories[idx],
      content: content.trim(),
      category: category?.trim() ? category.trim() : "general",
      updated_at: new Date().toISOString(),
    };
    mockMemories[idx] = updated;
    return updated;
  }
  return invoke<MemoryItem>("update_memory", { id, content, category: category ?? "general" });
}

export async function deleteMemory(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockMemories.findIndex((m) => m.id === id);
    if (idx !== -1) mockMemories.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_memory", { id });
}

export async function listMcpServers(): Promise<McpServer[]> {
  if (!isTauri()) return [...mockMcpServers];
  return invoke<McpServer[]>("list_mcp_servers");
}

export async function upsertMcpServer(input: UpsertMcpServerInput): Promise<McpServer> {
  if (!isTauri()) {
    if (!input.name.trim()) throw new Error("mcp server name must not be empty");
    if (!input.command.trim()) throw new Error("mcp server command must not be empty");
    if (input.id) {
      const idx = mockMcpServers.findIndex((s) => s.id === input.id);
      if (idx === -1) throw new Error(`mcp server not found: ${input.id}`);
      const updated: McpServer = {
        ...mockMcpServers[idx],
        name: input.name.trim(),
        description: input.description ?? mockMcpServers[idx].description,
        command: input.command.trim(),
        args_json: input.args_json ?? "[]",
        env_json: input.env_json ?? "{}",
        enabled: input.enabled ?? mockMcpServers[idx].enabled,
      };
      mockMcpServers[idx] = updated;
      return updated;
    }
    const server: McpServer = {
      id: uid(),
      name: input.name.trim(),
      description: input.description ?? "",
      command: input.command.trim(),
      args_json: input.args_json ?? "[]",
      env_json: input.env_json ?? "{}",
      enabled: input.enabled ?? true,
      created_at: new Date().toISOString(),
    };
    mockMcpServers.push(server);
    return server;
  }
  return invoke<McpServer>("upsert_mcp_server", { input });
}

export async function setMcpServerEnabled(id: string, enabled: boolean): Promise<McpServer> {
  if (!isTauri()) {
    const found = mockMcpServers.find((s) => s.id === id);
    if (!found) throw new Error(`mcp server not found: ${id}`);
    found.enabled = enabled;
    return { ...found };
  }
  return invoke<McpServer>("set_mcp_server_enabled", { id, enabled });
}

export async function deleteMcpServer(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockMcpServers.findIndex((s) => s.id === id);
    if (idx !== -1) mockMcpServers.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_mcp_server", { id });
}

/**
 * Probe an MCP executable by command string (e.g. "npx" or a path).
 * In browser fallback this assumes known runtimes are installed;
 * probe in the desktop app for a real PATH check.
 */
export async function probeMcpServer(command: string): Promise<McpHealth> {
  if (!isTauri()) {
    const binary = command.trim().split(/\s+/)[0] ?? "";
    if (!binary) return { available: false, message: "No command configured for this server." };
    const known = ["npx", "node", "uvx", "python", "python3", "uv", "bunx", "deno"];
    if (known.includes(binary.toLowerCase()) || binary.includes("/") || binary.includes("\\")) {
      return { available: true, message: `Browser preview: assuming '${binary}' is available. Probe in the desktop app for a real check.` };
    }
    return { available: false, message: `'${binary}' not found on PATH (browser preview). Probe in the desktop app for a real check.` };
  }
  return invoke<McpHealth>("probe_mcp_server", { serverId: null, command });
}

/** Probe a stored MCP server by id. */
export async function probeMcpServerById(server_id: string): Promise<McpHealth> {
  if (!isTauri()) {
    const found = mockMcpServers.find((s) => s.id === server_id);
    if (!found) throw new Error(`mcp server not found: ${server_id}`);
    return probeMcpServer(found.command);
  }
  return invoke<McpHealth>("probe_mcp_server", { serverId: server_id, command: null });
}

export async function listScheduledTasks(): Promise<ScheduledTask[]> {
  if (!isTauri()) return [...mockScheduledTasks];
  return invoke<ScheduledTask[]>("list_scheduled_tasks");
}

export async function createScheduledTask(input: CreateScheduledTaskInput): Promise<ScheduledTask> {
  if (!isTauri()) {
    if (!input.name.trim()) throw new Error("scheduled task name must not be empty");
    if (!input.prompt.trim()) throw new Error("scheduled task prompt must not be empty");
    if (!input.schedule_label.trim()) throw new Error("scheduled task schedule_label must not be empty");
    if (!input.cron_expr.trim()) throw new Error("scheduled task cron_expr must not be empty");
    const task: ScheduledTask = {
      id: uid(),
      name: input.name.trim(),
      prompt: input.prompt.trim(),
      schedule_label: input.schedule_label.trim(),
      cron_expr: input.cron_expr.trim(),
      enabled: true,
      last_run_at: null,
      created_at: new Date().toISOString(),
    };
    mockScheduledTasks.push(task);
    return task;
  }
  return invoke<ScheduledTask>("create_scheduled_task", { input });
}

export async function setScheduledTaskEnabled(id: string, enabled: boolean): Promise<ScheduledTask> {
  if (!isTauri()) {
    const found = mockScheduledTasks.find((t) => t.id === id);
    if (!found) throw new Error(`scheduled task not found: ${id}`);
    found.enabled = enabled;
    return { ...found };
  }
  return invoke<ScheduledTask>("set_scheduled_task_enabled", { id, enabled });
}

export async function deleteScheduledTask(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockScheduledTasks.findIndex((t) => t.id === id);
    if (idx !== -1) mockScheduledTasks.splice(idx, 1);
    return;
  }
  return invoke<void>("delete_scheduled_task", { id });
}

export async function runScheduledTaskNow(id: string): Promise<Conversation> {
  if (!isTauri()) {
    const task = mockScheduledTasks.find((t) => t.id === id);
    if (!task) throw new Error(`scheduled task not found: ${id}`);
    task.last_run_at = new Date().toISOString();
    const conv: Conversation = {
      id: uid(),
      title: task.name,
      project_id: null,
      pinned: false,
      model_id: null,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    mockConversations.unshift(conv);
    return conv;
  }
  return invoke<Conversation>("run_scheduled_task_now", { id });
}

/**
 * Transcribe base64 audio (recording) to text.
 * Browser fallback returns the deterministic QA transcript so voice UI
 * can be snapshotted without a microphone or API key.
 */
export async function transcribeAudio(audio_base64: string, mime_type: string): Promise<string> {
  if (!isTauri()) {
    return "Draft a 3-slide summary comparing sleep duration and memory recall.";
  }
  return invoke<string>("transcribe_audio", { audioBase64: audio_base64, mimeType: mime_type });
}

export type AgentUiEvent =
  | { type: "open_artifact"; artifact_id: string }
  | { type: "open_browser"; url: string }
  | { type: "open_browser_tab"; id?: string; url: string; title?: string }
  | { type: "switch_browser_tab"; id: string; url?: string }
  | { type: "close_browser_tab"; id: string }
  | { type: "artifacts_updated" }
  | { type: "browser_status"; status: string | null }
  | { type: "status"; status?: string; message?: string };

export async function onAgentUi(
  handler: (event: AgentUiEvent) => void,
): Promise<() => void> {
  if (!isTauri()) {
    return () => {};
  }
  return tauriListen<AgentUiEvent>("agent://ui", (e) => handler(e.payload));
}

// ---------------------------------------------------------------------------
// File attachments (#1) + browser screenshot capture + scheduler events
// ---------------------------------------------------------------------------

/**
 * Mirrors the Rust `AttachmentRecord` in `src-tauri/src/storage/mod.rs`
 * (snake_case fields, matching serde's default). Defined here rather than
 * in `types.ts` so the attachment surface stays self-contained.
 */
export interface Attachment {
  id: string;
  conversation_id: string | null;
  project_id: string | null;
  filename: string;
  mime_type: string;
  file_path: string | null;
  extracted_text: string;
  image_base64: string | null;
  byte_size: number;
  created_at: string;
}

/** Alias matching the Rust struct name. */
export type AttachmentRecord = Attachment;

/** Result of `browser_capture_screenshot` (mirrors BrowserPane's CaptureInfo). */
export interface BrowserCaptureResult {
  capture_id: string;
  path: string | null;
  width: number | null;
  height: number | null;
}

/** Payload emitted on `scheduler://task_due` by the Rust background ticker. */
export interface SchedulerTaskDueEvent {
  task_id: string;
  conversation_id: string;
  prompt: string;
}

/**
 * Attach (ingest) a file to a conversation. `base64Data` is the raw
 * base64 payload (a `data:` URL prefix, if present, is tolerated).
 * Browser fallback stores the row in-memory so the composer chips UI
 * can be developed without the Rust backend.
 */
export async function attachFileBytes(
  conversationId: string,
  filename: string,
  mimeType: string,
  base64Data: string,
): Promise<Attachment> {
  if (!isTauri()) {
    const name = filename.trim();
    if (!name) throw new Error("attachment filename must not be empty");
    const mime = mimeType.trim();
    if (!mime) throw new Error("attachment mime_type must not be empty");
    const isText = mime.startsWith("text/") || mime === "application/json";
    const attachment: Attachment = {
      id: uid(),
      conversation_id: conversationId,
      project_id: null,
      filename: name,
      mime_type: mime,
      file_path: null,
      extracted_text: isText ? tryDecodeTextPreview(base64Data) : "",
      image_base64: mime.startsWith("image/") ? base64Data : null,
      byte_size: base64ByteSize(base64Data),
      created_at: new Date().toISOString(),
    };
    const list = mockAttachments.get(conversationId) ?? [];
    list.push(attachment);
    mockAttachments.set(conversationId, list);
    return { ...attachment };
  }
  return invoke<Attachment>("attach_file_bytes", {
    conversationId,
    filename,
    mimeType,
    base64Data,
  });
}

export async function listAttachments(conversationId: string): Promise<Attachment[]> {
  if (!isTauri()) return [...(mockAttachments.get(conversationId) ?? [])];
  return invoke<Attachment[]>("list_attachments", { conversationId });
}

export async function deleteAttachment(id: string): Promise<void> {
  if (!isTauri()) {
    for (const [convId, list] of mockAttachments.entries()) {
      mockAttachments.set(convId, list.filter((a) => a.id !== id));
    }
    return;
  }
  return invoke<void>("delete_attachment", { id });
}

/**
 * Capture the live browser WebView as a PNG. Browser fallback returns a
 * deterministic mock capture so capture UI can be snapshotted offline.
 */
export async function browserCaptureScreenshot(): Promise<BrowserCaptureResult> {
  if (!isTauri()) {
    return { capture_id: uid(), path: null, width: 1280, height: 720 };
  }
  return invoke<BrowserCaptureResult>("browser_capture_screenshot");
}

/**
 * Subscribe to `scheduler://task_due` events. Returns an unsubscribe
 * function. In browser fallback mode this is a no-op.
 */
export async function onSchedulerTaskDue(
  cb: (event: SchedulerTaskDueEvent) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<SchedulerTaskDueEvent>("scheduler://task_due", (e) =>
    cb(e.payload),
  );
  return unlisten;
}

// ---------------------------------------------------------------------------
// Web Search settings (Built-in Free Search + BYOK providers)
// ---------------------------------------------------------------------------

/** Browser-fallback state for web search settings (never used in Tauri). */
let mockWebSearchProvider = "auto";
const mockWebSearchConfigured: Record<string, boolean> = {};

export async function getWebSearchConfig(): Promise<{ provider: string; configured: Record<string, boolean> }> {
  if (!isTauri()) {
    return { provider: mockWebSearchProvider, configured: { ...mockWebSearchConfigured } };
  }
  return invoke<{ provider: string; configured: Record<string, boolean> }>("get_web_search_config");
}

export async function setWebSearchProvider(provider: string, apiKey?: string | null): Promise<{ provider: string; configured: Record<string, boolean> }> {
  if (!isTauri()) {
    mockWebSearchProvider = provider;
    if (apiKey != null) {
      if (apiKey.trim()) {
        mockWebSearchConfigured[provider] = true;
      } else {
        delete mockWebSearchConfigured[provider];
      }
    }
    return { provider: mockWebSearchProvider, configured: { ...mockWebSearchConfigured } };
  }
  return invoke<{ provider: string; configured: Record<string, boolean> }>("set_web_search_provider", { provider, apiKey: apiKey ?? null });
}

export async function testWebSearch(query: string): Promise<{ ok: boolean; via: string; count: number; sample?: string | null; error?: string | null }> {
  if (!isTauri()) {
    const via = mockWebSearchProvider === "auto" ? "built-in" : mockWebSearchProvider;
    return {
      ok: true,
      via,
      count: 5,
      sample: "Tauri v2 — Build secure, lightweight desktop apps",
      error: null,
    };
  }
  return invoke<{ ok: boolean; via: string; count: number; sample?: string | null; error?: string | null }>("test_web_search", { query });
}

// ---------------------------------------------------------------------------
// Built-in Local AI (`local_ai` backend commands)
// ---------------------------------------------------------------------------
//
// Backend contract (src-tauri):
//   get_local_ai_status   -> LocalAiStatus
//   setup_local_ai        -> LocalAiStatus (resolves once installed + running)
//   cancel_local_ai_setup -> void
//   start_local_ai        -> LocalAiStatus
//   stop_local_ai         -> LocalAiStatus
//   events: "local_ai://progress" (LocalAiProgressEvent)
//           "local_ai://status"   (LocalAiStatus)
//
// Browser fallback keeps a tiny state machine so the Vite preview shows the
// real download bar and the installed/idle states. Add `?localAi=installed`
// or `?localAi=unsupported` to preview those two states.

const LOCAL_AI_MOCK_TOTAL_BYTES = Math.round(11 * 1024 ** 3);

function mockLocalAiVariant(): string | null {
  if (typeof window === "undefined") return null;
  try {
    return new URLSearchParams(window.location.search).get("localAi");
  } catch {
    return null;
  }
}

const MOCK_LOCAL_AI_VARIANT = mockLocalAiVariant();
const MOCK_LOCAL_AI_ELIGIBLE = MOCK_LOCAL_AI_VARIANT !== "unsupported";

const mockLocalAi: LocalAiStatus = {
  hardware: {
    has_nvidia_gpu: MOCK_LOCAL_AI_ELIGIBLE,
    gpu_name: MOCK_LOCAL_AI_ELIGIBLE ? "NVIDIA GeForce RTX 4070" : null,
    vram_mib: MOCK_LOCAL_AI_ELIGIBLE ? 12288 : 4096,
    eligible: MOCK_LOCAL_AI_ELIGIBLE,
    recommended_profile: "balanced",
    reason: MOCK_LOCAL_AI_ELIGIBLE
      ? null
      : "This computer doesn't have an NVIDIA graphics card with 10 GB of memory.",
  },
  installed: MOCK_LOCAL_AI_VARIANT === "installed",
  running: false,
  starting: false,
  downloading: false,
  provider_id: MOCK_LOCAL_AI_VARIANT === "installed" ? "local-ai" : null,
  model_id: MOCK_LOCAL_AI_VARIANT === "installed" ? "local-ai-model" : null,
  total_size_gb: 11,
  reused_existing: false,
};

const mockLocalAiProgressSubs = new Set<(ev: LocalAiProgressEvent) => void>();
const mockLocalAiStatusSubs = new Set<(status: LocalAiStatus) => void>();
let mockLocalAiTicker: number | null = null;
let mockLocalAiFinish: ((status: LocalAiStatus) => void) | null = null;
let mockLocalAiPercent = 0;

function snapshotLocalAiStatus(): LocalAiStatus {
  return { ...mockLocalAi, hardware: { ...mockLocalAi.hardware } };
}

function emitLocalAiStatus(): void {
  const snapshot = snapshotLocalAiStatus();
  for (const cb of [...mockLocalAiStatusSubs]) cb(snapshot);
}

function emitLocalAiProgress(ev: LocalAiProgressEvent): void {
  for (const cb of [...mockLocalAiProgressSubs]) cb(ev);
}

function clearMockLocalAiTicker(): void {
  if (mockLocalAiTicker !== null && typeof window !== "undefined") {
    window.clearInterval(mockLocalAiTicker);
  }
  mockLocalAiTicker = null;
}

function resolveMockLocalAiFinish(): void {
  const finish = mockLocalAiFinish;
  mockLocalAiFinish = null;
  finish?.(snapshotLocalAiStatus());
}

/** Reads the current built-in Local AI state. Browser fallback is a fake PC. */
export async function getLocalAiStatus(): Promise<LocalAiStatus> {
  if (!isTauri()) return snapshotLocalAiStatus();
  return invoke<LocalAiStatus>("get_local_ai_status");
}

/**
 * Download + install the built-in model, then start it. Resolves with the
 * final status; progress arrives on `local_ai://progress` meanwhile.
 */
export async function setupLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) return mockSetupLocalAi();
  return invoke<LocalAiStatus>("setup_local_ai");
}

/** Stop an in-flight download/install. Already-downloaded bytes are kept. */
export async function cancelLocalAiSetup(): Promise<void> {
  if (!isTauri()) {
    clearMockLocalAiTicker();
    mockLocalAi.downloading = false;
    mockLocalAiPercent = 0;
    emitLocalAiProgress({
      stage: "cancelled",
      label: "Setup cancelled",
      percent: 0,
      downloaded_bytes: 0,
      total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
      speed_mbps: 0,
      done: false,
      error: null,
    });
    emitLocalAiStatus();
    resolveMockLocalAiFinish();
    return;
  }
  return invoke<void>("cancel_local_ai_setup");
}

/** Wake the local server (it also wakes itself on the first chat message). */
export async function startLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) return mockStartLocalAi();
  return invoke<LocalAiStatus>("start_local_ai");
}

/** Put the local server to sleep now, freeing its memory. */
export async function stopLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) {
    mockLocalAi.running = false;
    mockLocalAi.starting = false;
    emitLocalAiStatus();
    return snapshotLocalAiStatus();
  }
  return invoke<LocalAiStatus>("stop_local_ai");
}

/** Stop Local AI, unregister its provider, and delete its ~11 GB local directory. */
export async function uninstallLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) {
    mockLocalAi.installed = false;
    mockLocalAi.running = false;
    mockLocalAi.starting = false;
    mockLocalAi.downloading = false;
    mockLocalAi.provider_id = null;
    mockLocalAi.model_id = null;
    emitLocalAiStatus();
    return snapshotLocalAiStatus();
  }
  return invoke<LocalAiStatus>("uninstall_local_ai");
}

/**
 * Subscribe to download progress. Returns an unsubscribe function.
 * In browser fallback mode the mock setup emits real progress events.
 */
export async function onLocalAiProgress(
  cb: (ev: LocalAiProgressEvent) => void,
): Promise<() => void> {
  if (!isTauri()) {
    mockLocalAiProgressSubs.add(cb);
    return () => {
      mockLocalAiProgressSubs.delete(cb);
    };
  }
  const unlisten = await tauriListen<LocalAiProgressEvent>("local_ai://progress", (e) =>
    cb(e.payload),
  );
  return unlisten;
}

/**
 * Subscribe to Local AI status changes (installed / running / starting).
 * Returns an unsubscribe function. In browser fallback mode the mock
 * state machine emits its own status updates.
 */
export async function onLocalAiStatus(
  cb: (status: LocalAiStatus) => void,
): Promise<() => void> {
  if (!isTauri()) {
    mockLocalAiStatusSubs.add(cb);
    return () => {
      mockLocalAiStatusSubs.delete(cb);
    };
  }
  const unlisten = await tauriListen<LocalAiStatus>("local_ai://status", (e) =>
    cb(e.payload),
  );
  return unlisten;
}

/** Browser-only fake download so the setup bar can be previewed and QA'd. */
function mockSetupLocalAi(): Promise<LocalAiStatus> {
  if (!MOCK_LOCAL_AI_ELIGIBLE) {
    return Promise.reject(
      new Error("This computer doesn't have a graphics card with enough memory for Local AI."),
    );
  }
  clearMockLocalAiTicker();
  resolveMockLocalAiFinish();
  if (mockLocalAi.installed) {
    mockLocalAi.starting = true;
    emitLocalAiStatus();
    return new Promise<LocalAiStatus>((resolve) => {
      mockLocalAiFinish = resolve;
      window.setTimeout(() => {
        mockLocalAi.starting = false;
        mockLocalAi.running = true;
        emitLocalAiStatus();
        resolveMockLocalAiFinish();
      }, 700);
    });
  }

  mockLocalAi.downloading = true;
  mockLocalAi.reused_existing = false;
  mockLocalAiPercent = 0;
  emitLocalAiStatus();
  emitLocalAiProgress({
    stage: "preparing",
    label: "Checking your PC…",
    percent: 0,
    downloaded_bytes: 0,
    total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
    speed_mbps: 0,
    done: false,
    error: null,
  });

  return new Promise<LocalAiStatus>((resolve) => {
    mockLocalAiFinish = resolve;
    mockLocalAiTicker = window.setInterval(() => {
      mockLocalAiPercent = Math.min(100, mockLocalAiPercent + 2.5);
      const percent = mockLocalAiPercent;
      const installing = percent >= 92;
      emitLocalAiProgress({
        stage: installing ? "installing" : "downloading",
        label: installing ? "Getting things ready…" : "Downloading your AI model…",
        percent,
        downloaded_bytes: Math.round((LOCAL_AI_MOCK_TOTAL_BYTES * percent) / 100),
        total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
        speed_mbps: installing ? 0 : 128.4,
        done: false,
        error: null,
      });

      if (percent >= 100) {
        clearMockLocalAiTicker();
        mockLocalAi.downloading = false;
        mockLocalAi.starting = true;
        emitLocalAiStatus();
        emitLocalAiProgress({
          stage: "starting",
          label: "Waking up your AI…",
          percent: 100,
          downloaded_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
          total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
          speed_mbps: 0,
          done: false,
          error: null,
        });
        window.setTimeout(() => {
          mockLocalAi.installed = true;
          mockLocalAi.starting = false;
          mockLocalAi.running = true;
          mockLocalAi.provider_id = "local-ai";
          mockLocalAi.model_id = "local-ai-model";
          emitLocalAiStatus();
          emitLocalAiProgress({
            stage: "ready",
            label: "Local AI is ready",
            percent: 100,
            downloaded_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
            total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
            speed_mbps: 0,
            done: true,
            error: null,
          });
          resolveMockLocalAiFinish();
        }, 900);
      }
    }, 140);
  });
}

/** Browser-only fake wake-up so the Settings status pill can be previewed. */
function mockStartLocalAi(): Promise<LocalAiStatus> {
  if (!mockLocalAi.installed) {
    return Promise.reject(new Error("Set up Local AI first."));
  }
  clearMockLocalAiTicker();
  resolveMockLocalAiFinish();
  mockLocalAi.starting = true;
  emitLocalAiStatus();
  return new Promise<LocalAiStatus>((resolve) => {
    mockLocalAiFinish = resolve;
    window.setTimeout(() => {
      mockLocalAi.starting = false;
      mockLocalAi.running = true;
      emitLocalAiStatus();
      resolveMockLocalAiFinish();
    }, 700);
  });
}

