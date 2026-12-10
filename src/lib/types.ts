/**
 * TypeScript mirrors of the Rust IPC structs in
 * `src-tauri/src/storage/mod.rs` and `src-tauri/src/providers/mod.rs`.
 * Field names use snake_case to match serde's default (no rename_all).
 * Keep this file in sync with the Rust structs.
 */

export type ProviderKind =
  | "openrouter"
  | "anthropic"
  | "chatgpt_oauth"
  | "opencode_go"
  | "mistral"
  | "mistral_vibe"
  | "command_code"
  | "ollama"
  | "strata"
  | "custom_openai"
  | "mock_studio"
  | "muse_code"
  | (string & {});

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

export type MountMode = "read_only" | "read_write_no_delete" | "read_write";

export interface Project {
  id: string;
  name: string;
  path: string | null;
  color: string | null;
  mount_mode?: MountMode;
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
  | {
      type: "done";
      conversation_id: string;
      message_id: string;
      tps?: number | null;
    }
  | {
      type: "error";
      conversation_id: string;
      message_id: string;
      error: string;
    }
  | {
      type: "context_usage";
      conversation_id: string;
      message_id: string;
      tokens_used: number;
      context_window: number;
      compacted: boolean;
    };

/**
 * Live context-window telemetry for one conversation, as stored by the
 * Zustand store (`contextUsageByConv`). Sourced from backend
 * `context_usage` stream events and manual `compact_conversation` calls.
 */
export interface ContextUsageState {
  tokensUsed: number;
  contextWindow: number;
  compacted: boolean;
  updatedAt: number;
}

/** Result mirror of the Rust `compact_conversation` command (snake_case JSON). */
export interface CompactConversationResult {
  tokens_used: number;
  context_window: number;
  compacted: boolean;
  messages_compacted: number;
}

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

/** Local PDF document returned by `read_local_pdf` (snake_case IPC mirror). */
export interface PdfDocumentState {
  path: string;
  name: string;
  base64: string;
  text_preview: string;
  byte_len: number;
}

/** Result of `check_muse_code_auth` (local Muse Code login probe). */
export interface MuseAuthStatus {
  available: boolean;
  path: string | null;
  reason: string | null;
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

export type Effort = "low" | "medium" | "high" | "xhigh" | "max" | "auto";

export type Theme = string;
export type ColorMode = "dark" | "light";
export type ArtifactKind = "doc" | "slides" | "sheet" | "design" | "whiteboard";

// ---------------------------------------------------------------------------
// Skills + usage summary (folder picker / mount mode contract)
// ---------------------------------------------------------------------------

export interface Skill {
  id: string;
  name: string;
  slug: string;
  description: string;
  instructions: string;
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface UsageSummary {
  total_input_tokens: number;
  total_output_tokens: number;
  total_calls: number;
  estimated_cost_usd: number;
}

export interface CreateSkillInput {
  name: string;
  slug: string;
  description?: string | null;
  instructions: string;
}

export interface UpdateSkillInput {
  id: string;
  name?: string | null;
  slug?: string | null;
  description?: string | null;
  instructions?: string | null;
  enabled?: boolean | null;
}

// ---------------------------------------------------------------------------
// Live-browser human-help handoff (`agent://human_help_needed`)
// ---------------------------------------------------------------------------

/** Payload emitted on `agent://human_help_needed` by the Rust agent loop. */
export interface HumanHelpRequest {
  id: string;
  conversation_id: string;
  reason: string;
  url?: string | null;
}

// ---------------------------------------------------------------------------
// Stable in-app updater (`check_for_update` / `install_update`)
// ---------------------------------------------------------------------------

/** Mirror of the Rust `UpdateInfo` in `src-tauri/src/updater/mod.rs`. */
export interface UpdateInfo {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  release_notes: string;
  release_url: string;
  download_url?: string | null;
  asset_name?: string | null;
  published_at?: string | null;
  last_install?: {
    outcome: "succeeded" | "reboot_required" | "cancelled" | "failed";
    message: string;
  } | null;
}

// ---------------------------------------------------------------------------
// Built-in Local AI (`get_local_ai_status` / `setup_local_ai` / …)
// ---------------------------------------------------------------------------
//
// One-click private model that ships with Kotoba: the backend checks the GPU,
// downloads the weights once, and runs them on a loopback OpenAI-compatible
// server. The frontend only ever shows plain-English wording.

export interface LocalAiHardwareInfo {
  /** True when a supported NVIDIA GPU was found on this PC. */
  has_nvidia_gpu: boolean;
  /** Marketing name of the detected GPU, e.g. `NVIDIA GeForce RTX 4070`. */
  gpu_name: string | null;
  /** Dedicated video memory in MiB (0 when unknown). */
  vram_mib: number;
  /** True when this PC can run the built-in model comfortably. */
  eligible: boolean;
  /** Backend suggestion for which model size to fetch (`small` | `balanced` | …). */
  recommended_profile: string;
  /** Why the PC is not eligible, in plain English (null when eligible). */
  reason: string | null;
}

export interface LocalAiStatus {
  hardware: LocalAiHardwareInfo;
  /** Weights are on disk and the provider row exists. */
  installed: boolean;
  /** The local server is answering requests right now. */
  running: boolean;
  /** The server is warming up. */
  starting: boolean;
  /** A download / install is in flight. */
  downloading: boolean;
  /** Provider row created by the backend (null before install). */
  provider_id: string | null;
  /** Model row created by the backend (null before install). */
  model_id: string | null;
  /** Download size in GB (weights + runtime). */
  total_size_gb: number;
  /** True when an existing download was adopted instead of re-fetched. */
  reused_existing: boolean;
  update_available?: boolean;
  rollback_available?: boolean;
  legacy_inkling?: boolean;
  generation_ready?: boolean;
  last_error?: string | null;
}

/** Payload emitted on `local_ai://progress` while installing or downloading. */
export interface LocalAiProgressEvent {
  /** Machine stage: `preparing` | `downloading` | `installing` | `starting` | `ready` | `error`. */
  stage: string;
  /** Human label for the stage, already safe to render. */
  label: string;
  /** 0–100. */
  percent: number;
  downloaded_bytes: number;
  total_bytes: number;
  /** Current transfer speed in MB/s (0 when not transferring). */
  speed_mbps: number;
  done: boolean;
  error: string | null;
}
