/**
 * Chat domain: conversations, messages, streaming, approvals, human-help
 * handoff and workspace search. Browser-fallback state lives here so the
 * composer / chat thread can be developed without the Rust backend.
 */
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  CompactConversationResult,
  Conversation,
  CreateConversationInput,
  HumanHelpRequest,
  Message,
  SearchHit,
  SendMessageInput,
  SendMessageResult,
  StreamEvent,
  UpdateConversationPatch,
} from "../types";
import { invoke, isTauri, uid } from "./core";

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
const mockMessages = new Map<string, Message[]>();

/** Snapshot of browser-fallback conversations for the app bootstrap. */
export function getMockConversationsSnapshot(): Conversation[] {
  return [...mockConversations];
}

/** Create a browser-fallback conversation for a fired scheduled task. */
export function createBrowserMockConversation(title: string): Conversation {
  const conv: Conversation = {
    id: uid(),
    title,
    project_id: null,
    pinned: false,
    model_id: null,
    created_at: new Date().toISOString(),
    updated_at: new Date().toISOString(),
  };
  mockConversations.unshift(conv);
  return conv;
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

/**
 * Manually compact a conversation's context on the backend
 * (`compact_conversation`), returning the post-compaction telemetry mirror
 * (`tokens_used` / `context_window` / `compacted` / `messages_compacted`).
 * Browser fallback estimates tokens from the mock transcript (chars / 4)
 * so the context ring can be exercised without the desktop backend.
 */
export async function compactConversation(
  conversationId: string,
): Promise<CompactConversationResult> {
  if (!isTauri()) {
    const chars = (mockMessages.get(conversationId) ?? []).reduce(
      (sum, m) => sum + (m.content?.length ?? 0) + (m.thinking?.length ?? 0),
      0,
    );
    return {
      tokens_used: Math.ceil(chars / 4),
      context_window: 128000,
      compacted: true,
      messages_compacted: 0,
    };
  }
  return invoke<CompactConversationResult>("compact_conversation", { conversationId });
}

export async function searchWorkspace(query: string): Promise<SearchHit[]> {
  if (!isTauri()) return [];
  return invoke<SearchHit[]>("search_workspace", { query });
}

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
