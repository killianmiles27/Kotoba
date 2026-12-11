import React, { useEffect, useRef, useState } from "react";
import { Trash2, X } from "lucide-react";

/**
 * Two-step inline delete confirm — the shared version of the pattern the
 * Sidebar conversation row has used since v1 (arm → confirm/cancel).
 *
 * First activation arms the button: it swaps to a danger-tinted Confirm
 * button plus a Cancel button, and auto-disarms after a few seconds so a
 * forgotten armed state cannot turn a later stray click into a delete.
 * Only Confirm runs `onConfirm`. Focus moves to Cancel when armed.
 * Escape returns focus to the trigger.
 *
 * Sizing stays with the caller: pass the same square/pill classes the old
 * single delete button used via `className`; Confirm/Cancel reuse them.
 */

const AUTO_DISARM_MS = 4000;

export interface ConfirmDeleteButtonProps {
  /** Accessible name of the delete trigger, e.g. `Delete memory foo`. */
  ariaLabel: string;
  /** Accessible name of the armed confirm button. Defaults to `Confirm: <ariaLabel>`. */
  confirmAriaLabel?: string;
  onConfirm: () => void;
  /** Base testid; confirm/cancel render as `<testId>-confirm` / `-cancel`. */
  testId?: string;
  title?: string;
  disabled?: boolean;
  /** Trigger classes (footprint + button style). Confirm/Cancel reuse them. */
  className?: string;
  style?: React.CSSProperties;
  iconClassName?: string;
  /** Visible content after the trash icon (e.g. a "Delete" text label). */
  children?: React.ReactNode;
  /** Visible text on the armed confirm button (labeled/toolbars). */
  confirmLabel?: string;
  /** Stop click bubbling (row/header toggles that act on click). */
  stopPropagation?: boolean;
}

export const ConfirmDeleteButton: React.FC<ConfirmDeleteButtonProps> = ({
  ariaLabel,
  confirmAriaLabel,
  onConfirm,
  testId,
  title,
  disabled = false,
  className = "",
  style,
  iconClassName = "h-[13px] w-[13px]",
  children,
  confirmLabel,
  stopPropagation = false,
}) => {
  const [armed, setArmed] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const armedRef = useRef<HTMLSpanElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);
  const refocusTriggerRef = useRef(false);

  useEffect(() => {
    if (!armed) return;
    const t = window.setTimeout(() => {
      refocusTriggerRef.current = armedRef.current?.contains(document.activeElement) ?? false;
      setArmed(false);
    }, AUTO_DISARM_MS);
    return () => window.clearTimeout(t);
  }, [armed]);

  useEffect(() => {
    if (armed) cancelRef.current?.focus();
  }, [armed]);

  // After a cancel/Escape disarm the trigger remounts — give focus back.
  useEffect(() => {
    if (!armed && refocusTriggerRef.current) {
      refocusTriggerRef.current = false;
      triggerRef.current?.focus();
    }
  }, [armed]);

  const disarmWithRefocus = () => {
    refocusTriggerRef.current = true;
    setArmed(false);
  };

  const guard = (e: React.MouseEvent) => {
    if (stopPropagation) e.stopPropagation();
  };

  if (!armed) {
    return (
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        onClick={(e) => {
          guard(e);
          setArmed(true);
        }}
        aria-label={ariaLabel}
        title={title ?? ariaLabel}
        data-testid={testId}
        className={className}
        style={style}
      >
        <Trash2 className={iconClassName} strokeWidth={1.75} aria-hidden="true" />
        {children}
      </button>
    );
  }

  return (
    <span
      ref={armedRef}
      className="inline-flex items-center gap-[2px]"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          disarmWithRefocus();
        }
      }}
    >
      <button
        type="button"
        disabled={disabled}
        onClick={(e) => {
          guard(e);
          setArmed(false);
          onConfirm();
        }}
        aria-label={confirmAriaLabel ?? `Confirm: ${ariaLabel}`}
        title={confirmLabel ?? "Confirm delete"}
        data-testid={testId ? `${testId}-confirm` : undefined}
        className={className}
        style={{ ...style, color: "var(--danger)", backgroundColor: "var(--danger-bg)" }}
      >
        <Trash2 className={iconClassName} strokeWidth={1.75} aria-hidden="true" />
        {confirmLabel ? <span>{confirmLabel}</span> : children}
      </button>
      <button
        ref={cancelRef}
        type="button"
        disabled={disabled}
        onClick={(e) => {
          guard(e);
          disarmWithRefocus();
        }}
        aria-label="Cancel delete"
        title="Keep it"
        data-testid={testId ? `${testId}-cancel` : undefined}
        className={className}
        style={{ ...style, color: "var(--muted)" }}
      >
        <X className={iconClassName} strokeWidth={1.75} aria-hidden="true" />
      </button>
    </span>
  );
};
