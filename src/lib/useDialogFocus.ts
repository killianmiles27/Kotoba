import { useEffect, useRef, type RefObject } from "react";

/**
 * Shared topmost-dialog focus management for the shell overlays
 * (command palette, onboarding, provider settings) and the autonomy
 * approval dialog.
 *
 * One module-level stack records which dialog is frontmost. Only the
 * frontmost dialog handles Escape and traps Tab, so stacked overlays
 * (e.g. a dialog opened over another) never close or leak focus
 * together. Each dialog saves the element focused before it opened
 * and restores it on close, which chains correctly across
 * Settings -> Add provider (Settings unmounts, Onboarding mounts in
 * the same commit: Settings' cleanup restores the original invoker
 * before Onboarding's setup saves it).
 *
 * No new dependencies — React only. Visual identity and the existing
 * `trapTab` focusable selector are unchanged from the per-file copies
 * this replaces.
 */

const dialogStack: string[] = [];

function registerDialog(id: string): void {
  const existing = dialogStack.indexOf(id);
  if (existing >= 0) dialogStack.splice(existing, 1);
  dialogStack.push(id);
}

function unregisterDialog(id: string): void {
  const existing = dialogStack.indexOf(id);
  if (existing >= 0) dialogStack.splice(existing, 1);
}

export function isTopDialog(id: string): boolean {
  return dialogStack[dialogStack.length - 1] === id;
}

export function hasOpenDialog(): boolean {
  return dialogStack.length > 0;
}

/** Keeps Tab / Shift+Tab cycling inside an open modal instead of leaking to the app shell. */
export function trapTab(
  e: { key: string; shiftKey: boolean; preventDefault: () => void },
  container: HTMLElement | null,
): void {
  if (e.key !== "Tab" || !container) return;
  const focusables = Array.from(
    container.querySelectorAll<HTMLElement>(
      'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
    ),
  ).filter((el) => el.tabIndex >= 0 && el.offsetParent !== null);
  if (focusables.length === 0) {
    e.preventDefault();
    return;
  }
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const active = document.activeElement as HTMLElement | null;
  const outside = !active || !container.contains(active);
  if (!e.shiftKey && (active === last || outside)) {
    e.preventDefault();
    first.focus();
  } else if (e.shiftKey && (active === first || outside)) {
    e.preventDefault();
    last.focus();
  }
}

interface UseDialogFocusOptions {
  open: boolean;
  onEscape?: () => void;
}

/**
 * Registers the dialog as topmost while open, traps Tab and handles
 * Escape only while topmost, and restores focus to the invoker on
 * close. Call this before any effect that moves focus into the
 * dialog (initial focus), so the invoker is saved first.
 */
export function useDialogFocus<T extends HTMLElement>(
  id: string,
  panelRef: RefObject<T | null>,
  options: UseDialogFocusOptions,
): void {
  const { open, onEscape } = options;
  const onEscapeRef = useRef(onEscape);
  onEscapeRef.current = onEscape;
  const savedInvokerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) return;
    registerDialog(id);
    savedInvokerRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;

    const onKeyDown = (e: KeyboardEvent) => {
      // Already handled by an earlier (capture-phase) listener: do not
      // also act on it, so one Escape never closes two overlays.
      if (e.defaultPrevented) return;
      if (!isTopDialog(id)) return;
      if (e.key === "Escape") {
        e.preventDefault();
        // Capture-phase listener: stopping propagation here prevents
        // the event reaching target/bubble window listeners (menus,
        // popovers, find pills) that would otherwise also close.
        e.stopPropagation();
        onEscapeRef.current?.();
        return;
      }
      trapTab(e, panelRef.current);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      unregisterDialog(id);
      const invoker = savedInvokerRef.current;
      savedInvokerRef.current = null;
      if (invoker && document.contains(invoker)) {
        invoker.focus();
      }
    };
  }, [id, open, panelRef]);
}
