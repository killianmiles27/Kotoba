/**
 * Workspace domain: app bootstrap, projects, knowledge (memories / skills),
 * attachments, the watchable browser, MCP, scheduler, usage, speech-to-text
 * and web-search settings. Browser-fallback state lives here so workspace UI
 * can be developed without the Rust backend.
 */
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  Bootstrap,
  Conversation,
  CreateProjectInput,
  CreateScheduledTaskInput,
  CreateSkillInput,
  McpHealth,
  McpServer,
  MemoryItem,
  MountMode,
  PageSnapshot,
  PdfDocumentState,
  Project,
  ScheduledTask,
  Skill,
  UpdateSkillInput,
  UpsertMcpServerInput,
  UsageSummary,
  MuseAuthStatus,
} from "../types";
import { getMockArtifactsSnapshot } from "./artifacts";
import { createBrowserMockConversation, getMockConversationsSnapshot } from "./chat";
import { base64ByteSize, invoke, isTauri, tryDecodeTextPreview, uid } from "./core";
import { getMockSettingsSnapshot } from "./localAi";

const MOCK_NOW = new Date().toISOString();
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
const mockAttachments = new Map<string, Attachment[]>();

export async function getAppBootstrap(): Promise<Bootstrap> {
  if (!isTauri()) {
    return {
      providers: [],
      models: [],
      projects: [...mockProjects],
      conversations: getMockConversationsSnapshot(),
      artifacts: getMockArtifactsSnapshot(),
      settings: getMockSettingsSnapshot(),
    };
  }
  return invoke<Bootstrap>("get_app_bootstrap");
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
 * Reset the live-browser session (`reset_browser_session`): close every
 * open tab and park the native WebView on `about:blank`. Called when the
 * browser pane closes or the user switches chats, so one chat's browsing
 * session never bleeds into the next. Best-effort by contract: browser
 * preview no-ops, and an older backend without the command falls back to
 * destroying the WebView (and still never throws to the caller).
 */
export async function resetBrowserSession(): Promise<void> {
  if (!isTauri()) return;
  try {
    await invoke<void>("reset_browser_session");
  } catch {
    try {
      await invoke<void>("browser_close");
    } catch {
      // Best-effort cleanup: a missing backend command must not surface.
    }
  }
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
    return createBrowserMockConversation(task.name);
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
  /** Owning message once sent; null/absent while still a composer chip. */
  message_id?: string | null;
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
      message_id: null,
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
