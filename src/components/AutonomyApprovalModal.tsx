import React, { useCallback, useEffect, useRef, useState } from "react";
import { ShieldCheck } from "lucide-react";
import { onToolApprovalNeeded, respondToolApproval } from "../lib/ipc";
import { useDialogFocus } from "../lib/useDialogFocus";

/**
 * Approval payloads from `agent://approval_needed`. The four binding fields
 * are optional: legacy events still render exactly as before, while
 * policy-bound requests carry the artifact/scope/expiry commitment.
 */
export interface ApprovalRequestItem {
  request_id: string;
  tool_name: string;
  summary: string;
  args_preview: string;
  target_path?: string;
  diff_sha256?: string;
  scope?: string;
  expires_at_utc?: string;
}

function formatExpiry(value: string | undefined): string | null {
  if (!value) return null;
  const parsed = new Date(value);
  return Number.isNaN(parsed.getTime())
    ? value.slice(0, 16)
    : `${parsed.toISOString().slice(11, 16)}Z`;
}

/** Small tactile keycap used in the approval footer. */
const Keycap: React.FC<{ children: React.ReactNode }> = ({ children }) => (
  <span
    className="font-mono-code shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px]"
    style={{
      backgroundColor: "var(--surface-2)",
      border: "1px solid var(--border)",
      borderBottomWidth: 2,
      color: "var(--ink-secondary)",
    }}
  >
    {children}
  </span>
);

/**
 * Fast, zero-blur, zero-framer-motion autonomy approval dialog.
 *
 * Subscribes to `agent://approval_needed` and queues pending tool calls.
 * The first queued request is shown with its tool name, summary, and a
 * compact monospace args preview. Approve is the primary action,
 * Deny is secondary; both resolve via `respond_tool_approval`.
 *
 * Surfaces are opaque (`--surface-solid`) with no backdrop-filter, so the
 * dialog paints instantly over a native child WebView.
 *
 * Stacking: `z-[90]` sits above the Work Harness drawer (`z-[80]`) and every
 * shell dialog, so a pending approval is never hidden behind another surface.
 */
export const AutonomyApprovalModal: React.FC<{ onVisibilityChange: (visible: boolean) => void }> = ({ onVisibilityChange }) => {
  const [pending, setPending] = useState<ApprovalRequestItem[]>([]);
  const [busy, setBusy] = useState(false);
  // Which answer is in flight, so the pressed button reports its own work
  // instead of both buttons just dimming out.
  const [decision, setDecision] = useState<"approve" | "deny" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);
  const unsubRef = useRef<(() => void) | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const denyRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    let cancelled = false;
    void onToolApprovalNeeded((event) => {
      if (cancelled) return;
      // `ipc.ts` keeps the legacy four-field public type; the runtime
      // payload may also carry the optional cryptographic binding fields.
      const ev = event as ApprovalRequestItem;
      setPending((prev) => {
        if (prev.some((p) => p.request_id === ev.request_id)) return prev;
        return [...prev, ev];
      });
    }).then((unsub) => {
      if (cancelled) {
        unsub();
        return;
      }
      unsubRef.current = unsub;
    });
    return () => {
      cancelled = true;
      unsubRef.current?.();
      unsubRef.current = null;
    };
  }, []);

  // Capture the request from the rendered queue (not from inside the
  // setPending updater, which React may defer). The request is removed
  // only after its IPC call succeeds, and only that exact ID — other
  // queued requests are preserved. On rejection the request stays in
  // the queue, an inline error is shown, and the user can retry.
  const answer = useCallback(
    (approved: boolean) => {
      // Synchronous re-entry guard: rapid clicks / key repeats must not
      // answer again while this request is in flight.
      if (busyRef.current) return;
      const current = pending[0];
      if (!current) return;
      const requestId = current.request_id;
      busyRef.current = true;
      setBusy(true);
      setDecision(approved ? "approve" : "deny");
      setError(null);
      void (async () => {
        try {
          await respondToolApproval(requestId, approved);
          setPending((prev) => prev.filter((p) => p.request_id !== requestId));
        } catch {
          setError("Could not record your decision. Please try again.");
        } finally {
          busyRef.current = false;
          setBusy(false);
          setDecision(null);
        }
      })();
    },
    [pending],
  );

  // Keyboard: Enter/Space activate the focused button natively — there
  // is intentionally no global Enter-to-approve shortcut. Esc denies,
  // but only while this dialog is topmost (shared dialog stack).
  // Focus is trapped inside the dialog and restored to the invoker on
  // close; initial focus lands on Deny (the safe default).
  const dialogOpen = pending.length > 0;
  useEffect(() => onVisibilityChange(dialogOpen), [dialogOpen, onVisibilityChange]);
  useDialogFocus("autonomy-approval", panelRef, {
    open: dialogOpen,
    onEscape: () => answer(false),
  });

  const currentRequestId = dialogOpen ? pending[0].request_id : null;
  useEffect(() => {
    if (!currentRequestId) return;
    denyRef.current?.focus();
  }, [currentRequestId]);

  // Disabling the focused button drops focus to <body>. When busy ends
  // (success advances the queue, or failure keeps this request for
  // retry), return focus to Deny — the safe default — in both cases.
  const prevBusyRef = useRef(false);
  useEffect(() => {
    const wasBusy = prevBusyRef.current;
    prevBusyRef.current = busy;
    if (wasBusy && !busy && dialogOpen) {
      denyRef.current?.focus();
    }
  }, [busy, dialogOpen]);

  if (pending.length === 0) return null;

  const current = pending[0];
  const queued = pending.length - 1;
  const hasBinding = [current.target_path, current.diff_sha256, current.scope, current.expires_at_utc]
    .some((field) => Boolean(field?.trim()));

  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-label="Tool approval requested"
      aria-describedby="autonomy-approval-summary"
      data-testid="autonomy-approval-modal"
      aria-busy={busy}
      className="fixed inset-0 z-[90] flex items-center justify-center p-[24px]"
      style={{ backgroundColor: "var(--modal-scrim)" }}
    >
      <div
        ref={panelRef}
        className="relative flex w-full max-w-[440px] flex-col overflow-hidden rounded-[var(--radius-modal)]"
        style={{
          backgroundColor: "var(--surface-solid)",
          border: "1px solid var(--border-strong)",
          boxShadow: "var(--shadow-floating)",
        }}
      >
        <span
          aria-hidden="true"
          className="pointer-events-none absolute top-0 left-[18px] h-[2px] w-[28px]"
          style={{ backgroundColor: "var(--accent)" }}
        />
        <div
          className="flex items-center gap-[10px] px-[18px] py-[14px]"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <span
            className="flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-[8px]"
            style={{
              backgroundColor: "var(--surface-2)",
              border: "1px solid var(--border)",
              color: "var(--accent)",
            }}
            aria-hidden="true"
          >
            <ShieldCheck className="h-[16px] w-[16px]" strokeWidth={1.75} />
          </span>
          <div className="min-w-0 flex-1">
            <div
              className="text-[14px] leading-[19px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              Approve tool call?
            </div>
            <div
              className="font-mono-code text-[11px] leading-[15px]"
              style={{ color: "var(--muted)" }}
            >
              {queued > 0 ? `${queued} more queued` : "Waiting on you"}
            </div>
          </div>
          <span
            className="font-mono-code shrink-0 rounded-[4px] px-[7px] py-[2px] text-[11px] leading-[16px] font-medium"
            style={{
              backgroundColor: "var(--surface-2)",
              border: "1px solid var(--border)",
              color: "var(--ink)",
            }}
          >
            {current.tool_name}
          </span>
        </div>

        <div className="flex flex-col gap-[10px] px-[18px] py-[14px]">
          <p
            id="autonomy-approval-summary"
            className="text-[13px] leading-[19px]"
            style={{ color: "var(--ink-secondary)" }}
          >
            {current.summary}
          </p>
          {hasBinding && (
            <>
              <p
                className="text-[11.5px] leading-[16px]"
                style={{ color: "var(--muted)" }}
              >
                This request is bound to the artifact, scope, and time window recorded below.
              </p>
              <details
                data-testid="approval-binding-details"
                className="rounded-[6px]"
                style={{
                  backgroundColor: "var(--surface-2)",
                  border: "1px solid var(--border)",
                  color: "var(--ink-secondary)",
                }}
              >
                <summary
                  className="font-mono-code flex cursor-pointer items-center gap-[6px] rounded-[6px] px-[8px] py-[6px] text-[10.5px] leading-[15px] font-semibold select-none"
                  style={{ color: "var(--ink)" }}
                >
                  <ShieldCheck
                    className="h-[11px] w-[11px] shrink-0"
                    style={{ color: "var(--presence-mint)" }}
                    strokeWidth={2}
                    aria-hidden="true"
                  />
                  Cryptographic binding details
                </summary>
                <div
                  className="space-y-[4px] border-t px-[10px] py-[8px] text-[10.5px] leading-[15px]"
                  style={{ borderColor: "var(--border)" }}
                >
                  {current.target_path && (
                    <div className="break-all">
                      <span style={{ color: "var(--muted)" }}>Target: </span>
                      <span style={{ color: "var(--ink-secondary)" }}>{current.target_path}</span>
                    </div>
                  )}
                  {current.diff_sha256 && (
                    <div className="break-all">
                      <span style={{ color: "var(--muted)" }}>diff_sha256: </span>
                      <code style={{ color: "var(--ink-secondary)" }}>{current.diff_sha256}</code>
                    </div>
                  )}
                  {current.scope && (
                    <div>
                      <span style={{ color: "var(--muted)" }}>Scope: </span>
                      <span style={{ color: "var(--ink-secondary)" }}>{current.scope}</span>
                    </div>
                  )}
                  {current.expires_at_utc && (
                    <div className="break-all">
                      <span style={{ color: "var(--muted)" }}>expires_at_utc: </span>
                      <code style={{ color: "var(--ink-secondary)" }}>{current.expires_at_utc}</code>
                      {formatExpiry(current.expires_at_utc) ? ` (${formatExpiry(current.expires_at_utc)})` : ""}
                    </div>
                  )}
                </div>
              </details>
            </>
          )}
          {current.args_preview && (
            <pre
              data-testid="approval-args-preview"
              className="font-mono-code max-h-[140px] overflow-auto whitespace-pre-wrap break-words rounded-[8px] px-[10px] py-[8px] text-[11.5px] leading-[17px]"
              style={{
                backgroundColor: "var(--code-bg)",
                border: "1px solid var(--border)",
                color: "var(--ink-secondary)",
              }}
            >
              {current.args_preview}
            </pre>
          )}
          {error && (
            <p
              role="alert"
              data-testid="approval-error"
              className="flex items-start gap-[7px] overflow-hidden rounded-[var(--radius-control)] px-[11px] py-[8px] text-[11.5px] leading-[17px]"
              style={{
                backgroundColor: "var(--danger-bg)",
                border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
                color: "var(--danger)",
              }}
            >
              <ShieldCheck className="mt-[2px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
              <span className="min-w-0 flex-1">{error}</span>
            </p>
          )}
          <div className="flex items-center justify-end gap-[8px] pt-[2px]">
            <button
              ref={denyRef}
              type="button"
              onClick={() => answer(false)}
              disabled={busy}
              aria-label={`Deny ${current.tool_name}`}
              data-testid="approval-deny"
              className="kt-btn-secondary kt-press flex h-[34px] items-center gap-[6px] px-[16px] text-[13px] leading-[18px] font-medium disabled:opacity-50"
            >
              {decision === "deny" && (
                <span
                  aria-hidden="true"
                  className="h-[10px] w-[10px] animate-spin rounded-full"
                  style={{ border: "1.5px solid var(--border-strong)", borderTopColor: "var(--ink)" }}
                />
              )}
              <span>{decision === "deny" ? "Denying…" : "Deny"}</span>
            </button>
            <button
              type="button"
              onClick={() => answer(true)}
              disabled={busy}
              aria-label={`Approve ${current.tool_name}`}
              data-testid="approval-approve"
              className="kt-btn-primary kt-press flex h-[34px] items-center gap-[6px] px-[16px] text-[13px] leading-[18px] font-semibold disabled:opacity-50"
            >
              {decision === "approve" && (
                <span
                  aria-hidden="true"
                  className="h-[10px] w-[10px] animate-spin rounded-full"
                  style={{ border: "1.5px solid var(--accent-btn-ink)", borderTopColor: "transparent" }}
                />
              )}
              <span>{decision === "approve" ? "Approving…" : "Approve"}</span>
            </button>
          </div>
          <div
            className="flex items-center justify-center gap-[6px] text-[11px] leading-[15px]"
            style={{ color: "var(--muted)" }}
          >
            <Keycap>esc</Keycap>
            <span>deny</span>
            <span aria-hidden="true">·</span>
            <Keycap>↵</Keycap>
            <span>act on the focused button</span>
          </div>
        </div>
      </div>
    </div>
  );
};
