import React, { useState, useRef, useEffect, useCallback, useMemo } from "react";
import { Search, Check, SlidersHorizontal, Star } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import type { Effort, Model } from "../../lib/types";
import styles from "./ModelPickerPanel.module.css";

/**
 * Reasoning effort, kept to four clear levels. The backend still accepts
 * `xhigh` / `max`; those are folded into `High` here (see `normalizeEffort`)
 * so the bar never overflows a narrow split pane and never shows a level the
 * user cannot get back to.
 */
const EFFORTS: { id: Effort; label: string }[] = [
  { id: "auto", label: "Auto" },
  { id: "low", label: "Low" },
  { id: "medium", label: "Med" },
  { id: "high", label: "High" },
];

/** Map any stored effort (including legacy `xhigh` / `max`) to one of the four. */
function normalizeEffort(effort: Effort): Effort {
  if (effort === "xhigh" || effort === "max") return "high";
  return EFFORTS.some((e) => e.id === effort) ? effort : "auto";
}

/** 500000 → "500K", 1000000 → "1M", 128000 → "128K". */
function formatContextWindow(value: number | null | undefined): string | null {
  if (!value || value <= 0) return null;
  if (value >= 1_000_000) {
    const millions = value / 1_000_000;
    return `${Number.isInteger(millions) ? millions : millions.toFixed(1)}M`;
  }
  if (value >= 1_000) return `${Math.round(value / 1_000)}K`;
  return String(value);
}

const ContextBadge: React.FC<{ model: Model; selected: boolean }> = ({ model, selected }) => {
  const label = formatContextWindow(model.context_window);
  if (!label) return null;
  return (
    <span
      className="font-mono-code tabular-nums flex h-[18px] shrink-0 items-center rounded-[4px] px-[5px] text-[10.5px] leading-[14px] tracking-[0.03em]"
      style={{
        backgroundColor: selected ? "var(--accent-soft)" : "var(--surface-2)",
        border: `1px solid ${selected ? "var(--accent)" : "var(--border)"}`,
        color: selected ? "var(--accent)" : "var(--muted)",
      }}
      title={`${model.context_window?.toLocaleString()} token context window`}
      aria-label={`${label} context window`}
    >
      {label}
    </span>
  );
};

interface ModelPickerPanelProps {
  open: boolean;
  placement?: "top" | "bottom";
  maxHeight?: number | null;
  panelWidth?: number | null;
  onOpenProviders: () => void;
  onClose: (refocus?: boolean) => void;
}

/**
 * Popover panel for ModelPickerPopover. Synchronous and lightweight (CSS
 * entry only, static effort indicator) so the menu is usable immediately.
 */
export const ModelPickerPanel: React.FC<ModelPickerPanelProps> = ({
  open,
  placement = "top",
  maxHeight = null,
  panelWidth = null,
  onOpenProviders,
  onClose,
}) => {
  const providers = useKotobaStore((s) => s.providers);
  const models = useKotobaStore((s) => s.models);
  const selectedModelId = useKotobaStore((s) => s.selectedModelId);
  const defaultModelId = useKotobaStore((s) => s.defaultModelId);
  const selectedEffort = useKotobaStore((s) => s.selectedEffort);
  const setSelectedModel = useKotobaStore((s) => s.setSelectedModel);
  const setDefaultModel = useKotobaStore((s) => s.setDefaultModel);
  const setSelectedEffort = useKotobaStore((s) => s.setSelectedEffort);

  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const enabledModels = useMemo(
    () => models.filter((m) => m.enabled),
    [models],
  );
  const activeModel =
    enabledModels.find((m) => m.id === selectedModelId) ?? enabledModels[0] ?? null;

  const q = query.trim().toLowerCase();
  const filtered = useMemo(
    () =>
      enabledModels.filter(
        (m) =>
          m.display_name.toLowerCase().includes(q) ||
          m.model_id.toLowerCase().includes(q),
      ),
    [enabledModels, q],
  );

  const grouped = useMemo(() => {
    const result: { providerName: string; items: Model[] }[] = [];
    for (const p of providers) {
      const items = filtered.filter((m) => m.provider_id === p.id);
      if (items.length > 0) {
        result.push({ providerName: p.name, items });
      }
    }
    return result;
  }, [providers, filtered]);

  // Flattened order used by ArrowUp / ArrowDown / Enter, matching visual order.
  const flatModels = useMemo(() => grouped.flatMap((g) => g.items), [grouped]);

  // Opening lands the roving highlight on the current model.
  useEffect(() => {
    if (!open) return;
    const index = flatModels.findIndex((m) => m.id === activeModel?.id);
    setActiveIndex(index >= 0 ? index : 0);
    // Focus search so ArrowUp / ArrowDown / Enter work immediately.
    const focusId = window.setTimeout(() => searchRef.current?.focus(), 20);
    return () => window.clearTimeout(focusId);
    // Only re-seed on open, not on every list mutation while browsing.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (!open) setQuery("");
  }, [open]);

  // Typing narrows the list; keep the highlight inside bounds and start over
  // at the top of the filtered set so Enter always picks what the eye sees.
  useEffect(() => {
    setActiveIndex(0);
  }, [q]);

  useEffect(() => {
    setActiveIndex((index) => Math.min(index, Math.max(flatModels.length - 1, 0)));
  }, [flatModels.length]);

  useEffect(() => {
    if (!open) return;
    optionRefs.current[activeIndex]?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open]);

  const chooseModel = useCallback(
    (model: Model) => {
      setSelectedModel(model.id);
      onClose();
    },
    [setSelectedModel, onClose],
  );

  const handleListKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.nativeEvent.isComposing) return;
    const count = flatModels.length;
    if (count === 0) return;

    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIndex((i) => (i + 1) % count);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIndex((i) => (i - 1 + count) % count);
    } else if (e.key === "Home") {
      e.preventDefault();
      setActiveIndex(0);
    } else if (e.key === "End") {
      e.preventDefault();
      setActiveIndex(count - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const target = flatModels[activeIndex];
      if (target) chooseModel(target);
    } else if (e.key === "Tab") {
      // Let focus escape naturally, but keep the popover tidy.
      onClose(false);
    }
  };

  if (!open) return null;

  let optionCursor = -1;

  return (
    <div
          role="dialog"
          aria-label="Model selector"
          data-testid="model-picker-popover"
          className={`absolute right-0 z-40 flex w-[320px] max-w-[calc(100vw-16px)] flex-col overflow-hidden rounded-[9px] ${
            placement === "bottom" ? "top-[38px]" : "bottom-[40px]"
          } ${
            placement === "bottom"
              ? styles.panelFromAbove
              : styles.panelFromBelow
          }`}
          style={{
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
            transformOrigin: placement === "bottom" ? "top right" : "bottom right",
            maxHeight: maxHeight ?? undefined,
            width: panelWidth ?? undefined,
          }}
        >
          {/* Effort tabs: 4 levels, 28px text controls, 2px underline on active */}
          <div
            className="flex shrink-0 flex-wrap items-center justify-between gap-x-[8px] gap-y-[2px] py-[7px] pl-[12px] pr-[8px]"
            style={{ borderBottom: "1px solid var(--border)" }}
          >
            <span
              className="font-mono-code shrink-0 text-[10.5px] leading-[16px] font-medium uppercase tracking-[0.09em]"
              style={{ color: "var(--muted)" }}
            >
              Effort
            </span>
            <div
              role="group"
              aria-label="Reasoning effort"
              className="flex min-w-0 items-center gap-[1px]"
            >
              {EFFORTS.map((e) => {
                const active = normalizeEffort(selectedEffort) === e.id;
                return (
                  <button
                    key={e.id}
                    type="button"
                    onClick={() => {
                      // Clicking the level already shown is a no-op, so a
                      // legacy xhigh/max is never silently downgraded.
                      if (normalizeEffort(selectedEffort) !== e.id) setSelectedEffort(e.id);
                    }}
                    aria-pressed={active}
                    className={`kt-transition relative flex h-[28px] shrink-0 items-center rounded-[4px] px-[7px] text-[12px] leading-[16px] font-medium ${
                      active
                        ? "text-[var(--ink)]"
                        : "text-[var(--ink-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
                    }`}
                  >
                    {e.label}
                    {active && (
                      <span
                        className={styles.effortUnderline}
                        aria-hidden="true"
                      />
                    )}
                  </button>
                );
              })}
            </div>
          </div>

          {/* 36px Search row */}
          <div
            className="flex h-[36px] shrink-0 items-center gap-[8px] pl-[12px] pr-[10px]"
            style={{ borderBottom: "1px solid var(--border)" }}
          >
            <Search
              className="h-[14px] w-[14px] shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--muted)" }}
              aria-hidden="true"
            />
            <input
              ref={searchRef}
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={handleListKeyDown}
              placeholder="Search enabled models…"
              aria-label="Filter enabled models"
              role="combobox"
              aria-expanded={open}
              aria-controls="model-picker-listbox"
              aria-autocomplete="list"
              aria-activedescendant={
                flatModels[activeIndex] ? `model-option-${flatModels[activeIndex].id}` : undefined
              }
              className="h-full flex-1 bg-transparent text-[13px] leading-[18px] outline-none"
              style={{ color: "var(--ink)" }}
            />
            {flatModels.length > 0 && (
              <span
                className="font-mono-code tabular-nums shrink-0 text-[10.5px] leading-[16px]"
                style={{ color: "var(--muted)" }}
                aria-hidden="true"
              >
                {String(activeIndex + 1).padStart(2, "0")}/{String(flatModels.length).padStart(2, "0")}
              </span>
            )}
          </div>

          {/* 240px max scroll list */}
          <div
            ref={listRef}
            id="model-picker-listbox"
            role="listbox"
            aria-label="Enabled models"
            onKeyDown={handleListKeyDown}
            className="min-h-0 flex-1 max-h-[240px] overflow-y-auto p-[4px]"
          >
            {grouped.length === 0 ? (
              <div
                className="px-[12px] py-[20px] text-center text-[12px] leading-[16px]"
                style={{ color: "var(--muted)" }}
              >
                {enabledModels.length === 0
                  ? "No models connected."
                  : "No enabled models match your search."}
              </div>
            ) : (
              grouped.map((g) => (
                <div
                  key={g.providerName}
                  role="group"
                  aria-label={g.providerName}
                  className="mb-[4px] last:mb-0"
                >
                  <div
                    aria-hidden="true"
                    className="flex items-center gap-[6px] px-[8px] pb-[3px] pt-[5px]"
                  >
                    <span
                      className="font-mono-code truncate text-[10px] leading-[14px] font-medium uppercase tracking-[0.1em]"
                      style={{ color: "var(--muted)" }}
                    >
                      {g.providerName}
                    </span>
                    <span
                      className="h-px flex-1"
                      style={{ backgroundColor: "var(--border)" }}
                      aria-hidden="true"
                    />
                  </div>
                  {g.items.map((m) => {
                    optionCursor += 1;
                    const index = optionCursor;
                    const isSelected = activeModel?.id === m.id;
                    const isActive = index === activeIndex;
                    const isDefault = defaultModelId === m.id;
                    return (
                      <div
                        key={m.id}
                        role="presentation"
                        className="flex w-full items-center"
                      >
                      <button
                        id={`model-option-${m.id}`}
                        type="button"
                        role="option"
                        aria-selected={isSelected}
                        tabIndex={-1}
                        ref={(el) => {
                          optionRefs.current[index] = el;
                        }}
                        onMouseEnter={() => {
                          if (activeIndex !== index) setActiveIndex(index);
                        }}
                        onClick={() => chooseModel(m)}
                        className={`kt-transition relative flex h-[34px] min-w-0 flex-1 items-center justify-between gap-[8px] rounded-[5px] px-[8px] text-left text-[13px] leading-[18px] ${
                          isSelected
                            ? "bg-[var(--accent-soft)] font-medium text-[var(--ink)]"
                            : "font-normal text-[var(--ink)]"
                        } ${isActive && !isSelected ? "bg-[var(--surface-hover)]" : ""}`}
                        style={
                          isActive
                            ? { boxShadow: "inset 0 0 0 1px var(--border-strong)" }
                            : undefined
                        }
                      >
                        {isSelected && (
                          <span
                            className="absolute left-0 top-[7px] bottom-[7px] w-[2px] rounded-full"
                            style={{ backgroundColor: "var(--accent)" }}
                            aria-hidden="true"
                          />
                        )}
                        <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap pl-[2px]">
                          {m.display_name}
                        </span>
                        {isDefault && (
                          <span
                            className="font-mono-code flex h-[16px] shrink-0 items-center rounded-[3px] px-[4px] text-[9px] leading-[12px] tracking-[0.08em] uppercase"
                            style={{
                              backgroundColor: "var(--surface-2)",
                              border: "1px solid var(--border)",
                              color: "var(--muted)",
                            }}
                          >
                            Default
                          </span>
                        )}
                        <ContextBadge model={m} selected={isSelected} />
                        {isSelected && (
                          <Check
                            className="h-[14px] w-[14px] shrink-0"
                            strokeWidth={2}
                            style={{ color: "var(--accent)" }}
                            aria-hidden="true"
                          />
                        )}
                      </button>
                      <button
                        type="button"
                        aria-label={isDefault ? "Default model" : "Set as default"}
                        title={isDefault ? "Default model" : "Set as default"}
                        data-testid={`set-default-${m.id}`}
                        aria-pressed={isDefault}
                        onClick={(e) => {
                          e.stopPropagation();
                          void setDefaultModel(m.id);
                        }}
                        className="kt-transition flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-[4px] hover:bg-[var(--surface-hover)]"
                        style={{
                          color: isDefault ? "var(--accent)" : "var(--muted)",
                        }}
                      >
                        <Star
                          className="h-[14px] w-[14px]"
                          strokeWidth={1.75}
                          fill={isDefault ? "currentColor" : "none"}
                          aria-hidden="true"
                        />
                      </button>
                      </div>
                    );
                  })}
                </div>
              ))
            )}
          </div>

          {/* Footer action */}
          <div style={{ borderTop: "1px solid var(--border)" }} className="shrink-0 p-[4px]">
            <button
              type="button"
              tabIndex={0}
              onClick={() => {
                onClose(false);
                onOpenProviders();
              }}
              className="kt-btn-secondary flex h-[32px] w-full items-center justify-center gap-[6px] px-[8px] text-[12px] leading-[16px] font-medium"
            >
              <SlidersHorizontal className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>Manage providers &amp; models</span>
            </button>
            <div
              className="font-mono-code flex items-center justify-center gap-[10px] pb-[2px] pt-[3px] text-[10px] leading-[14px]"
              style={{ color: "var(--muted)" }}
              aria-hidden="true"
            >
              <span>↑↓ navigate</span>
              <span>↵ select</span>
              <span>esc close</span>
            </div>
          </div>
        </div>
  );
};
