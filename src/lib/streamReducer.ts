/**
 * Pure, deterministic reducer for **one chat turn's** stream.
 *
 * The Zustand store (`src/lib/store.ts`) keeps a `StreamingState` per
 * conversation that is rendered 60+ times a second while a model writes. The
 * state machine lives here instead, with three properties the old inline
 * `switch` in the event listener could not offer:
 *
 * 1. **Pure** — no clocks, no randomness, no I/O, no mutation of the input.
 *    `reduceStreamEvent(state, event)` is a total function of its arguments,
 *    so frontend property tests can fuzz it directly without Tauri, React or
 *    Zustand.
 * 2. **Deterministic** — the same event sequence always yields the same
 *    state, and folding a sequence is just `reduce` (`reduceStreamEvents`).
 * 3. **Terminal states are absorbing** — once a turn reaches `done`,
 *    `stopped` (the user pressed Stop) or `error`, every later delta / tool /
 *    terminal event is ignored and the *identical* state object is returned.
 *    A late frame from a cancelled or finished turn can therefore never
 *    resurrect the spinner, re-open a red error banner, or corrupt the next
 *    turn (audit finding L3 / "cancel renders a red cancelled error").
 *
 * User-visible consequence of the cancellation rule: pressing Stop produces a
 * calm `stopped` phase with `error: null`, never the red error banner, because
 * the backend reports cancellation as the literal error string `"cancelled"`.
 */

/** Lifecycle phase of a single assistant turn. */
export type StreamPhase = "streaming" | "done" | "stopped" | "error";

/** One tool invocation observed on the stream. */
export interface StreamToolCall {
  tool_call_id: string;
  name: string;
  args_json: string;
  result_summary: string | null;
}

/** Latest backend context-window telemetry reported for a turn. */
export interface StreamContextUsage {
  tokensUsed: number;
  contextWindow: number;
  compacted: boolean;
}

/** Authoritative turn-scoped state. Immutable: every reduce returns a new object when it changes. */
export interface StreamTurnState {
  phase: StreamPhase;
  text: string;
  thinking: string;
  toolCalls: StreamToolCall[];
  /** Human-facing error text; only ever set in the `error` phase. */
  error: string | null;
  /** Assistant message id this turn belongs to (first event wins). */
  messageId: string | null;
  /** Backend-reported tokens/second on `done`, when provided. */
  tps: number | null;
  /** Latest `context_usage` telemetry for this turn, when reported. */
  contextUsage: StreamContextUsage | null;
}

/**
 * The render-facing projection of a turn. Mirrors `StreamingState` in
 * `src/lib/store.ts` so the store can map between the two with no coupling in
 * this direction (this module imports nothing).
 */
export interface StreamViewState {
  text: string;
  thinking: string;
  toolCalls: StreamToolCall[];
  isStreaming: boolean;
  error: string | null;
}

/**
 * Everything the backend can report that affects a single turn. Field names
 * are camelCase here so tests read cleanly; `store.ts` adapts the snake_case
 * `StreamEvent` union into these on the boundary.
 */
export type StreamReducerEvent =
  | { type: "start"; messageId?: string | null }
  | { type: "text_delta"; delta: string; messageId?: string | null }
  | { type: "thinking_delta"; delta: string; messageId?: string | null }
  | {
      type: "tool_call_start";
      toolCallId: string;
      name: string;
      argsJson: string;
      messageId?: string | null;
    }
  | {
      type: "tool_call_end";
      toolCallId: string;
      resultSummary: string | null;
      messageId?: string | null;
    }
  | { type: "done"; tps?: number | null; messageId?: string | null }
  | { type: "error"; error: string; messageId?: string | null }
  | {
      type: "context_usage";
      tokensUsed: number;
      contextWindow: number;
      compacted: boolean;
      messageId?: string | null;
    }
  /** The user pressed Stop (or the pane was torn down on purpose). */
  | { type: "cancel" };

/** Backend cancellation marker: `Err("cancelled".into())` in `commands/mod.rs`. */
export const STREAM_CANCELLED_ERROR = "cancelled";

/**
 * True when a stream error string means "the user stopped this turn" rather
 * than "something broke". Backends spell it `cancelled` / `canceled`, and some
 * providers wrap it (`request cancelled`, `AbortError: aborted`); only those
 * exact shapes count, so a real failure that merely *mentions* cancelling in
 * prose still surfaces as an error.
 */
export function isCancellationError(raw: string | null | undefined): boolean {
  const text = (raw ?? "").trim().toLowerCase();
  if (!text) return false;
  const bare = text.replace(/^[a-z]*error:\s*/, "").trim();
  return (
    bare === STREAM_CANCELLED_ERROR ||
    bare === "canceled" ||
    bare === "cancelled by user" ||
    bare === "canceled by user" ||
    bare === "aborted" ||
    bare === "request cancelled" ||
    bare === "request canceled" ||
    bare === "stream cancelled" ||
    bare === "stream canceled" ||
    bare === "generation cancelled" ||
    bare === "generation canceled"
  );
}

/** `done` / `stopped` / `error` never leave those phases. */
export function isTerminalPhase(phase: StreamPhase): boolean {
  return phase !== "streaming";
}

/** A fresh turn, already streaming (a turn only exists once it starts). */
export function createStreamTurn(messageId: string | null = null): StreamTurnState {
  return {
    phase: "streaming",
    text: "",
    thinking: "",
    toolCalls: [],
    error: null,
    messageId,
    tps: null,
    contextUsage: null,
  };
}

/**
 * Infer a phase from a legacy view (state written before `phase` existed).
 * `isStreaming` wins; otherwise an error means `error`, and a quiet finished
 * turn is treated as `done`.
 */
export function inferStreamPhase(view: {
  isStreaming: boolean;
  error: string | null;
}): StreamPhase {
  if (view.isStreaming) return "streaming";
  return view.error ? "error" : "done";
}

/** View → turn. Accepts an optional explicit phase (the store passes its own). */
export function viewToTurnState(
  view: StreamViewState,
  phase: StreamPhase = inferStreamPhase(view),
): StreamTurnState {
  return {
    phase,
    text: view.text ?? "",
    thinking: view.thinking ?? "",
    toolCalls: view.toolCalls ?? [],
    // An error only survives in the error phase; a stopped/done turn is calm.
    error: phase === "error" ? (view.error ?? null) : null,
    messageId: null,
    tps: null,
    // The render view carries no telemetry; the store's `contextUsageByConv`
    // map is authoritative and survives across turns.
    contextUsage: null,
  };
}

/** Turn → view (what the UI renders). */
export function turnToViewState(turn: StreamTurnState): StreamViewState {
  return {
    text: turn.text,
    thinking: turn.thinking,
    toolCalls: turn.toolCalls,
    isStreaming: turn.phase === "streaming",
    error: turn.phase === "error" ? turn.error : null,
  };
}

function sameMessageId(state: StreamTurnState, incoming: string | null | undefined): string | null {
  // First event wins: a turn is scoped to one assistant message id.
  if (state.messageId) return state.messageId;
  return incoming ?? null;
}

/**
 * Apply one stream event to one turn.
 *
 * Total, pure and non-mutating. Terminal phases absorb every event except
 * `start` (which begins a new turn), and absorption returns the *same* object
 * so callers can cheaply detect saturation in tests and memoized renders.
 * An unknown `tool_call_end` id is a no-op (it never fabricates a tool row).
 */
export function reduceStreamEvent(
  state: StreamTurnState,
  event: StreamReducerEvent,
): StreamTurnState {
  if (event.type === "start") {
    return createStreamTurn(event.messageId ?? null);
  }

  // Terminal states are absorbing: no late delta can revive the spinner and
  // no late error can repaint a stopped/done turn.
  if (isTerminalPhase(state.phase)) return state;

  switch (event.type) {
    case "text_delta": {
      if (!event.delta) return state;
      return {
        ...state,
        text: state.text + event.delta,
        messageId: sameMessageId(state, event.messageId),
      };
    }
    case "thinking_delta": {
      if (!event.delta) return state;
      return {
        ...state,
        thinking: state.thinking + event.delta,
        messageId: sameMessageId(state, event.messageId),
      };
    }
    case "tool_call_start": {
      if (state.toolCalls.some((t) => t.tool_call_id === event.toolCallId)) {
        // Duplicate start: keep the first record (idempotent replay).
        return { ...state, messageId: sameMessageId(state, event.messageId) };
      }
      return {
        ...state,
        messageId: sameMessageId(state, event.messageId),
        toolCalls: [
          ...state.toolCalls,
          {
            tool_call_id: event.toolCallId,
            name: event.name,
            args_json: event.argsJson,
            result_summary: null,
          },
        ],
      };
    }
    case "tool_call_end": {
      const index = state.toolCalls.findIndex((t) => t.tool_call_id === event.toolCallId);
      if (index === -1) {
        return { ...state, messageId: sameMessageId(state, event.messageId) };
      }
      const toolCalls = state.toolCalls.map((tool, i) =>
        i === index ? { ...tool, result_summary: event.resultSummary } : tool,
      );
      return { ...state, toolCalls, messageId: sameMessageId(state, event.messageId) };
    }
    case "context_usage": {
      return {
        ...state,
        contextUsage: {
          tokensUsed: Math.max(0, Math.floor(event.tokensUsed) || 0),
          contextWindow: Math.max(0, Math.floor(event.contextWindow) || 0),
          compacted: Boolean(event.compacted),
        },
        messageId: sameMessageId(state, event.messageId),
      };
    }
    case "done": {
      return {
        ...state,
        phase: "done",
        error: null,
        tps: typeof event.tps === "number" && event.tps > 0 ? event.tps : null,
        messageId: sameMessageId(state, event.messageId),
      };
    }
    case "error": {
      // Stop is not a failure: map cancellation to the neutral `stopped` phase
      // so the UI never paints a red banner over a deliberate user action.
      if (isCancellationError(event.error)) {
        return {
          ...state,
          phase: "stopped",
          error: null,
          messageId: sameMessageId(state, event.messageId),
        };
      }
      return {
        ...state,
        phase: "error",
        error: event.error,
        messageId: sameMessageId(state, event.messageId),
      };
    }
    case "cancel": {
      return { ...state, phase: "stopped", error: null };
    }
  }
}

/** Fold a sequence of events over a turn (the property-test entry point). */
export function reduceStreamEvents(
  state: StreamTurnState,
  events: readonly StreamReducerEvent[],
): StreamTurnState {
  let next = state;
  for (const event of events) {
    next = reduceStreamEvent(next, event);
  }
  return next;
}
