import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type {
  FocusEvent,
  KeyboardEvent as ReactKeyboardEvent,
  MouseEvent as ReactMouseEvent,
  RefObject,
} from "react";

/**
 * APG menu-button keyboard + dismissal behaviour for the composer
 * Create (+) and Project menus (HomeView).
 *
 * What this owns (and what it deliberately does not):
 * - Disclosure semantics are applied at the call site (`aria-haspopup="menu"`,
 *   `aria-expanded`, `aria-controls` on the trigger; `role="menu"` + `id` on
 *   the panel). This hook owns input behaviour only.
 * - Roving `tabIndex`: only the active item is `0`, the rest are `-1`, so Tab
 *   enters at the active item and leaves after it instead of walking every
 *   item. Opening via keyboard moves focus in (first item, or last for
 *   ArrowUp); opening via mouse leaves focus on the trigger
 *   (`event.detail === 0` distinguishes the two) so mouse users are not
 *   stolen away from the button.
 * - ArrowDown/ArrowUp (wrap), Home/End, single-character typeahead,
 *   Escape (close + return focus to the trigger, stopping propagation so a
 *   modal behind the menu does not also close), Tab (not intercepted: the
 *   browser moves focus and the wrapper blur closes without stealing it).
 * - Outside `mousedown` closes without calling `focus()` on anything, so
 *   the clicked element keeps the focus/click it was given — except inside a
 *   small coyote window: the first 180ms after opening (click-origin grace)
 *   and a 10px halo around the trigger+panel union (the visual gap the user
 *   crosses on the way to an item). Those are slips, not dismissals.
 * - Every window listener is gated on `open` and the Escape fallback only
 *   acts when `document.activeElement` is inside the wrapper. Keys from the
 *   composer textarea, palette input, or any modal are therefore never
 *   intercepted. No caret keys, Enter/Space, or modifier shortcuts are
 *   handled here: Enter/Space activation is the native button click.
 * - Item count is read from the DOM at event time, so a project list that
 *   grows/shrinks while the menu is open cannot desync the roving index
 *   used at render time beyond a single wrap.
 */

type OpenFocusTarget = "first" | "last" | null;

export interface UseMenuKeyboardOptions {
  open: boolean;
  containerRef: RefObject<HTMLDivElement | null>;
  triggerRef: RefObject<HTMLButtonElement | null>;
  /** Open this menu (the caller also closes the sibling menu). */
  onRequestOpen: () => void;
  /** Close this menu silently, without moving focus. */
  onRequestClose: () => void;
}

export interface MenuItemProps {
  tabIndex: number;
  onFocus: () => void;
}

export interface UseMenuKeyboardResult {
  onTriggerClick: (e: ReactMouseEvent<HTMLButtonElement>) => void;
  onTriggerKeyDown: (e: ReactKeyboardEvent<HTMLButtonElement>) => void;
  onMenuKeyDown: (e: ReactKeyboardEvent<HTMLDivElement>) => void;
  onWrapperBlur: (e: FocusEvent<HTMLDivElement>) => void;
  getItemProps: (index: number) => MenuItemProps;
  closeWithFocusReturn: () => void;
}

const ITEM_SELECTOR =
  'button[role="menuitem"], button[role="menuitemradio"], button[role="menuitemcheckbox"]';
const PANEL_SELECTOR = '[role="menu"], [role="menubar"]';

/**
 * Coyote time for menu dismissal.
 *
 * `OPEN_GUARD_MS`: an outside mousedown in the first frames after opening is
 * a click-origin artefact (double click-through on the trigger), not intent to
 * dismiss.
 * `CORRIDOR_SLOP_PX`: the panel floats 4-8px below its 32px trigger, so the
 * gap is a document-level dead zone. A click landing within this halo of the
 * trigger+panel union is a pointer slip on the way to an item, so it must not
 * close the menu.
 */
const OPEN_GUARD_MS = 180;
const CORRIDOR_SLOP_PX = 10;

export function useMenuKeyboard({
  open,
  containerRef,
  triggerRef,
  onRequestOpen,
  onRequestClose,
}: UseMenuKeyboardOptions): UseMenuKeyboardResult {
  const [activeIndex, setActiveIndex] = useState(0);
  const pendingFocusRef = useRef<OpenFocusTarget>(null);
  const openedAtRef = useRef(0);

  // Point-in-coyote-corridor test against the live trigger + panel rects.
  // Read at event time (never cached): the panel can flip above/below and
  // the trigger can move while the menu is open.
  const isInCoyoteCorridor = useCallback(
    (x: number, y: number): boolean => {
      const root = containerRef.current;
      const trigger = triggerRef.current;
      if (!root || !trigger) return false;
      const triggerRect = trigger.getBoundingClientRect();
      const panel = root.querySelector(PANEL_SELECTOR) as HTMLElement | null;
      const panelRect = panel?.getBoundingClientRect() ?? triggerRect;
      const left = Math.min(triggerRect.left, panelRect.left) - CORRIDOR_SLOP_PX;
      const right = Math.max(triggerRect.right, panelRect.right) + CORRIDOR_SLOP_PX;
      const top = Math.min(triggerRect.top, panelRect.top) - CORRIDOR_SLOP_PX;
      const bottom = Math.max(triggerRect.bottom, panelRect.bottom) + CORRIDOR_SLOP_PX;
      return x >= left && x <= right && y >= top && y <= bottom;
    },
    [containerRef, triggerRef],
  );

  const getItems = useCallback((): HTMLButtonElement[] => {
    const root = containerRef.current;
    if (!root) return [];
    return Array.from(root.querySelectorAll<HTMLButtonElement>(ITEM_SELECTOR));
  }, [containerRef]);

  const focusItem = useCallback(
    (index: number) => {
      const items = getItems();
      if (items.length === 0) return;
      const wrapped = ((index % items.length) + items.length) % items.length;
      setActiveIndex(wrapped);
      items[wrapped]?.focus();
    },
    [getItems],
  );

  // On the closed -> open transition: reset the roving index and move focus
  // in only when the open was keyboard-initiated.
  const wasOpenRef = useRef(open);
  useLayoutEffect(() => {
    const wasOpen = wasOpenRef.current;
    wasOpenRef.current = open;
    if (open && !wasOpen) {
      openedAtRef.current = performance.now();
      const items = getItems();
      if (items.length === 0) {
        setActiveIndex(0);
        pendingFocusRef.current = null;
        return;
      }
      const target = pendingFocusRef.current === "last" ? items.length - 1 : 0;
      setActiveIndex(target);
      if (pendingFocusRef.current !== null) {
        items[target]?.focus();
      }
      pendingFocusRef.current = null;
    } else if (!open) {
      // Reset for the next open; never move focus here (callers decide).
      setActiveIndex(0);
    }
  }, [open, getItems]);

  const closeWithFocusReturn = useCallback(() => {
    onRequestClose();
    triggerRef.current?.focus();
  }, [onRequestClose, triggerRef]);

  const closeWithoutFocus = useCallback(() => {
    onRequestClose();
  }, [onRequestClose]);

  const openMenu = useCallback(
    (target: OpenFocusTarget) => {
      pendingFocusRef.current = target;
      onRequestOpen();
    },
    [onRequestOpen],
  );

  const onTriggerClick = useCallback(
    (e: ReactMouseEvent<HTMLButtonElement>) => {
      if (open) {
        // Toggling closed: focus is already on the trigger, keep it there.
        onRequestClose();
        return;
      }
      // Keyboard activation (Enter/Space) arrives with detail 0; mouse
      // clicks do not steal focus into the menu.
      pendingFocusRef.current = e.detail === 0 ? "first" : null;
      onRequestOpen();
    },
    [open, onRequestOpen, onRequestClose],
  );

  const onTriggerKeyDown = useCallback(
    (e: ReactKeyboardEvent<HTMLButtonElement>) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (!open) openMenu("first");
        else focusItem(0);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        if (!open) openMenu("last");
        else focusItem(getItems().length - 1);
        return;
      }
      if (e.key === "Escape" && open) {
        e.preventDefault();
        e.stopPropagation();
        closeWithoutFocus();
        return;
      }
      // Enter/Space/Home/End and everything else: leave the native button
      // behaviour alone (no hijack of page- or editor-level shortcuts).
    },
    [open, openMenu, focusItem, getItems, closeWithoutFocus],
  );

  const onMenuKeyDown = useCallback(
    (e: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!open) return;
      switch (e.key) {
        case "ArrowDown":
          e.preventDefault();
          focusItem(activeIndex + 1);
          return;
        case "ArrowUp":
          e.preventDefault();
          focusItem(activeIndex - 1);
          return;
        case "Home":
          e.preventDefault();
          focusItem(0);
          return;
        case "End":
          e.preventDefault();
          focusItem(getItems().length - 1);
          return;
        case "Escape":
          e.preventDefault();
          e.stopPropagation();
          closeWithFocusReturn();
          return;
        default:
          break;
      }
      // Typeahead: one printable character (no modifiers) jumps to the next
      // item whose label starts with it, wrapping. Holding a character
      // repeats the key, which naturally cycles through matches.
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const items = getItems();
        if (items.length === 0) return;
        const needle = e.key.toLowerCase();
        for (let step = 1; step <= items.length; step += 1) {
          const idx = (activeIndex + step) % items.length;
          const label = items[idx]?.textContent?.trim().toLowerCase() ?? "";
          if (label.startsWith(needle)) {
            e.preventDefault();
            focusItem(idx);
            return;
          }
        }
      }
      // Tab is intentionally unhandled: the browser moves focus to the next
      // tabbable element and `onWrapperBlur` closes the menu without
      // stealing that move. Enter/Space activate via the native click.
    },
    [open, activeIndex, focusItem, getItems, closeWithFocusReturn],
  );

  const onWrapperBlur = useCallback(
    (e: FocusEvent<HTMLDivElement>) => {
      if (!open) return;
      const next = e.relatedTarget as Node | null;
      if (next && containerRef.current?.contains(next)) return;
      // Focus left the wrapper (Tab, pointer, or programmatic): close
      // silently so the destination keeps focus.
      closeWithoutFocus();
    },
    [open, containerRef, closeWithoutFocus],
  );

  const getItemProps = useCallback(
    (index: number): MenuItemProps => ({
      tabIndex: index === activeIndex ? 0 : -1,
      onFocus: () => {
        if (index !== activeIndex) setActiveIndex(index);
      },
    }),
    [activeIndex],
  );

  // Outside `mousedown` + scoped Escape fallback, both gated on `open` so
  // nothing is listened for while the menu is closed.
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const root = containerRef.current;
      if (!root) return;
      if (root.contains(e.target as Node)) return;
      // Click-origin grace: a stray click in the first frames after the menu
      // opens must not eat it.
      if (performance.now() - openedAtRef.current < OPEN_GUARD_MS) return;
      // Coyote time: a click in the trigger-panel gap is a slip, keep it open.
      if (isInCoyoteCorridor(e.clientX, e.clientY)) return;
      closeWithoutFocus();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const ae = document.activeElement;
      if (ae && containerRef.current?.contains(ae as Node)) {
        e.preventDefault();
        closeWithFocusReturn();
      }
      // Focus elsewhere (palette, modal, textarea): leave the key alone so
      // the surface that owns focus handles its own Escape.
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open, containerRef, closeWithFocusReturn, closeWithoutFocus, isInCoyoteCorridor]);

  return {
    onTriggerClick,
    onTriggerKeyDown,
    onMenuKeyDown,
    onWrapperBlur,
    getItemProps,
    closeWithFocusReturn,
  };
}
