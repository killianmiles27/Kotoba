import React, { useState, useRef, useEffect, useCallback, useMemo } from "react";
import { ChevronDown } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { getVisibleBounds } from "../../lib/domBounds";
import { ModelPickerPanel } from "./ModelPickerPanel";

interface ModelPickerPopoverProps {
  onOpenProviders: () => void;
  compact?: boolean;
  narrow?: boolean;
  placement?: "top" | "bottom";
}

const PANEL_WIDTH = 320;
const PANEL_MIN_USABLE = 260;
const PANEL_MIN_HEIGHT = 180;
const PANEL_MARGIN = 8;
const PANEL_GAP = 8;

export const ModelPickerPopover: React.FC<ModelPickerPopoverProps> = ({
  onOpenProviders,
  compact = false,
  narrow = false,
  placement = "top",
}) => {
  const models = useKotobaStore((s) => s.models);
  const selectedModelId = useKotobaStore((s) => s.selectedModelId);

  const [open, setOpen] = useState(false);
  const [resolvedPlacement, setResolvedPlacement] =
    useState<"top" | "bottom">(placement);
  const [panelMaxHeight, setPanelMaxHeight] = useState<number | null>(null);
  const [panelWidth, setPanelWidth] = useState<number | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);

  const enabledModels = useMemo(
    () => models.filter((m) => m.enabled),
    [models],
  );
  const activeModel =
    enabledModels.find((m) => m.id === selectedModelId) ?? enabledModels[0] ?? null;
  const triggerLabel = activeModel ? activeModel.display_name : "Select model";
  const maxWidthClass = narrow
    ? "max-w-[96px]"
    : compact
      ? "max-w-[124px]"
      : "max-w-[180px]";

  const measurePanel = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const clip = getVisibleBounds(trigger);
    const availTop = Math.floor(rect.top - PANEL_GAP - clip.top - PANEL_MARGIN);
    const availBottom = Math.floor(
      clip.bottom - rect.bottom - PANEL_GAP - PANEL_MARGIN,
    );
    const availFor = (side: "top" | "bottom") =>
      side === "bottom" ? availBottom : availTop;
    const other: "top" | "bottom" = placement === "bottom" ? "top" : "bottom";
    // Keep the caller's preferred side when it has usable room; otherwise flip
    // to the side with more space so the menu does not clip in short panes.
    const chosen =
      availFor(placement) >= PANEL_MIN_USABLE
        ? placement
        : availFor(other) > availFor(placement)
          ? other
          : placement;
    setResolvedPlacement(chosen);
    setPanelMaxHeight(Math.max(PANEL_MIN_HEIGHT, Math.max(availFor(chosen), 0)));
    const availWidth = Math.floor(rect.right - clip.left - PANEL_MARGIN);
    setPanelWidth(Math.max(0, Math.min(PANEL_WIDTH, availWidth)) || null);
  }, [placement]);

  const openPanel = useCallback(() => {
    measurePanel();
    setOpen(true);
  }, [measurePanel]);

  const closePopover = useCallback((refocus = true) => {
    setOpen(false);
    if (refocus) triggerRef.current?.focus();
  }, []);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        closePopover(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        closePopover();
      }
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    window.addEventListener("resize", measurePanel);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", measurePanel);
    };
  }, [open, closePopover, measurePanel]);

  return (
    <div className="relative" ref={containerRef}>
      <button
        ref={triggerRef}
        type="button"
        onClick={() => {
          if (open) closePopover(false);
          else openPanel();
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            openPanel();
          }
        }}
        aria-label={`Select model and effort (${triggerLabel})`}
        aria-haspopup="dialog"
        title={triggerLabel}
        aria-expanded={open}
        data-testid="model-picker-trigger"
        className={`kt-btn-secondary flex h-[32px] items-center gap-[4px] px-[8px] text-[13px] leading-[18px] font-medium ${maxWidthClass}`}
      >
        <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
          {triggerLabel}
        </span>
        <ChevronDown
          className={`h-[14px] w-[14px] shrink-0 transition-transform duration-150 ${
            open ? "rotate-180" : ""
          }`}
          strokeWidth={1.75}
          style={{ color: "var(--muted)" }}
          aria-hidden="true"
        />
      </button>

      {open && (
        <ModelPickerPanel
          open={open}
          placement={resolvedPlacement}
          maxHeight={panelMaxHeight}
          panelWidth={panelWidth}
          onOpenProviders={onOpenProviders}
          onClose={closePopover}
        />
      )}
    </div>
  );
};
