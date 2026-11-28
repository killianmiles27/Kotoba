/**
 * TypeScript mirrors of the Rust IPC structs in
 * `src-tauri/src/storage/mod.rs` and `src-tauri/src/providers/mod.rs`.
 * Field names use snake_case to match serde's default (no rename_all).
 * Keep this file in sync with the Rust structs.
 */

export interface Provider {
  id: string;
  name: string;
  kind: string;
  base_url: string | null;
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface Model {
  id: string;
  provider_id: string;
  model_id: string;
  display_name: string;
  context_window: number | null;
  capabilities: string;
  enabled: boolean;
  is_recommended: boolean;
}

export interface Project {
  id: string;
  name: string;
  path: string | null;
  color: string | null;
  created_at: string;
  updated_at: string;
}

export interface Conversation {
  id: string;
  title: string;
  project_id: string | null;
  pinned: boolean;
  model_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface Message {
  id: string;
  conversation_id: string;
  role: string;
  content: string;
  thinking: string | null;
  tool_calls_json: string | null;
  created_at: string;
}

export interface Artifact {
  id: string;
  conversation_id: string | null;
  project_id: string | null;
  kind: string;
  title: string;
  content_json: string;
  created_at: string;
  updated_at: string;
}

export interface ArtifactVersion {
  id: string;
  artifact_id: string;
  version: number;
  content_json: string;
  created_at: string;
}

export interface Setting {
  key: string;
  value: string;
}

export interface Bootstrap {
  providers: Provider[];
  models: Model[];
  projects: Project[];
  conversations: Conversation[];
  artifacts: Artifact[];
  settings: Record<string, string>;
}

export interface CreateConversationInput {
  title?: string | null;
  project_id?: string | null;
  model_id?: string | null;
}

export interface UpdateConversationPatch {
  title?: string | null;
  pinned?: boolean | null;
}

export interface CreateProjectInput {
  name: string;
  path?: string | null;
  color?: string | null;
}

// ---------------------------------------------------------------------------
// M1: Providers / Streaming Chat / Search
// ---------------------------------------------------------------------------

export interface LocalProviderProbe {
  ollama_detected: boolean;
  ollama_url: string;
  ollama_models: number;
  strata_detected: boolean;
  strata_url: string;
}

export interface AddProviderInput {
  name: string;
  kind: string;
  base_url?: string | null;
  api_key?: string | null;
}

export interface SendMessageInput {
  conversation_id: string;
  content: string;
  model_id?: string | null;
  effort?: string | null;
  system_prompt?: string | null;
}

export interface SendMessageResult {
  user_message: Message;
  assistant_message: Message;
}

export interface SearchHit {
  conversation_id: string;
  conversation_title: string;
  message_id: string;
  role: string;
  snippet: string;
  created_at: string;
}

export type StreamEvent =
  | {
      type: "text_delta";
      conversation_id: string;
      message_id: string;
      delta: string;
    }
  | {
      type: "thinking_delta";
      conversation_id: string;
      message_id: string;
      delta: string;
    }
  | {
      type: "tool_call_start";
      conversation_id: string;
      message_id: string;
      tool_call_id: string;
      name: string;
      args_json: string;
    }
  | {
      type: "tool_call_end";
      conversation_id: string;
      message_id: string;
      tool_call_id: string;
      result_summary: string;
    }
  | { type: "done"; conversation_id: string; message_id: string }
  | {
      type: "error";
      conversation_id: string;
      message_id: string;
      error: string;
    };

// ---------------------------------------------------------------------------
// M2: Artifacts CRUD / versions / comments / export / doc co-editing
// ---------------------------------------------------------------------------

export interface ArtifactComment {
  id: string;
  artifact_id: string;
  anchor_text: string;
  body: string;
  author: string;
  resolved: boolean;
  created_at: string;
}

export interface ExportResult {
  path: string;
  format: string;
  bytes_written: number;
  engine: string;
}

export interface DocOutlineSection {
  id: string;
  heading: string;
  placeholder: string;
}

export type DocStreamEvent =
  | { type: "outline_ready"; artifact_id: string; sections: DocOutlineSection[] }
  | { type: "section_start"; artifact_id: string; section_id: string; heading: string }
  | { type: "section_delta"; artifact_id: string; section_id: string; delta: string }
  | { type: "done"; artifact_id: string }
  | { type: "error"; artifact_id: string; error: string };

export interface CreateArtifactInput {
  conversation_id?: string | null;
  project_id?: string | null;
  kind: string;
  title: string;
  content_json?: string | null;
}

export interface UpdateArtifactInput {
  title?: string | null;
  content_json?: string | null;
  save_version?: boolean | null;
}

// ---------------------------------------------------------------------------
// M4: Watchable in-app browser + reader fetch
// ---------------------------------------------------------------------------

/** A single link discovered on a page by `browser_fetch_markdown`. */
export interface PageLink {
  text: string;
  href: string;
}

/** Reader snapshot of a web page (title, excerpt, top links). */
export interface PageSnapshot {
  url: string;
  title: string;
  excerpt: string;
  links: PageLink[];
}

/** A browser tab in the M4 Browser Pane. */
export interface BrowserTab {
  id: string;
  title: string;
  url: string;
}

// ---------------------------------------------------------------------------
// M5/M6: editable memories, MCP plugin hub, scheduled tasks, ASCII backdrop
// ---------------------------------------------------------------------------

export interface MemoryItem {
  id: string;
  content: string;
  category: string;
  created_at: string;
  updated_at: string;
}

export interface McpServer {
  id: string;
  name: string;
  description: string;
  command: string;
  args_json: string;
  env_json: string;
  enabled: boolean;
  created_at: string;
}

export interface McpHealth {
  available: boolean;
  message: string;
}

export interface ScheduledTask {
  id: string;
  name: string;
  prompt: string;
  schedule_label: string;
  cron_expr: string;
  enabled: boolean;
  last_run_at: string | null;
  created_at: string;
}

export interface UpsertMcpServerInput {
  id?: string | null;
  name: string;
  description?: string | null;
  command: string;
  args_json?: string | null;
  env_json?: string | null;
  enabled?: boolean | null;
}

export interface CreateScheduledTaskInput {
  name: string;
  prompt: string;
  schedule_label: string;
  cron_expr: string;
}

export type AsciiMode = "on" | "subtle" | "off";

export type PreviewMode = "true_paper" | "themed";

export type Effort = "low" | "medium" | "high" | "auto";

export type Theme = string;
export type ColorMode = "dark" | "light";
export type ArtifactKind = "doc" | "slides" | "sheet" | "design" | "whiteboard";
