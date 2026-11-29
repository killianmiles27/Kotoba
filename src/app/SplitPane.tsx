import React, { useRef, useState, useEffect, useCallback } from "react";

interface SplitPaneProps {
  left: React.ReactNode;
  right: React.ReactNode;
  ratio: number;
  onChangeRatio: (ratio: number) => void;
  rightFullscreen?: boolean;
}

const SEPARATOR_WIDTH = 8;
const MIN_LEFT_PX = 290;
const MIN_RIGHT_PX = 380;
const MIN_SPLIT_CONTENT_W = MIN_LEFT_PX + MIN_RIGHT_PX; // 670px

export const SplitPane: React.FC<SplitPaneProps> = ({
  left,
  right,
  ratio,
  onChangeRatio,
  rightFullscreen = false,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [containerWidth, setContainerWidth] = useState(1000);
  const [dragging, setDragging] = useState(false);
  const [highlighted, setHighlighted] = useState(false);
  // Local ratio used only while dragging: pointer moves update this at rAF
  // speed, so the Zustand store (and the whole App shell) is not re-rendered
  // on every pixel. The committed `ratio` prop is written on pointerup.
  const [dragRatio, setDragRatio] = useState<number | null>(null);
  const dragRafRef = useRef<number | null>(null);
  const pendingClientXRef = useRef<number | null>(null);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const update = () => setContainerWidth(el.clientWidth);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const contentW = Math.max(0, containerWidth - SEPARATOR_WIDTH);
  const canSplit = contentW >= MIN_SPLIT_CONTENT_W;

  const minLeft = Math.max(MIN_LEFT_PX, Math.round(0.26 * contentW));
  const maxLeft = Math.min(Math.round(0.65 * contentW), contentW - MIN_RIGHT_PX);
  const effectiveRatio = dragRatio ?? ratio;
  const clampedLeftPx = canSplit
    ? Math.max(minLeft, Math.min(Math.round(effectiveRatio * contentW), maxLeft))
    : 0;

  const setLeftPx = useCallback(
    (nextPx: number) => {
      if (contentW <= 0) return;
      const clamped = Math.max(minLeft, Math.min(nextPx, maxLeft));
      onChangeRatio(clamped / contentW);
    },
    [contentW, minLeft, maxLeft, onChangeRatio],
  );

  // Local-only variant used during drag: updates dragRatio, never the store.
  const setLeftPxLocal = useCallback(
    (nextPx: number) => {
      if (contentW <= 0) return;
      const clamped = Math.max(minLeft, Math.min(nextPx, maxLeft));
      setDragRatio(clamped / contentW);
    },
    [contentW, minLeft, maxLeft],
  );

  const cancelPendingDragFrame = useCallback(() => {
    if (dragRafRef.current !== null) {
      cancelAnimationFrame(dragRafRef.current);
      dragRafRef.current = null;
    }
  }, []);

  useEffect(() => cancelPendingDragFrame, [cancelPendingDragFrame]);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    pendingClientXRef.current = null;
    setDragRatio(ratio);
    setDragging(true);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    const rect = containerRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= SEPARATOR_WIDTH) return;
    pendingClientXRef.current = e.clientX;
    if (dragRafRef.current !== null) return;
    dragRafRef.current = requestAnimationFrame(() => {
      dragRafRef.current = null;
      const pendingX = pendingClientXRef.current;
      pendingClientXRef.current = null;
      if (pendingX === null) return;
      const r = containerRef.current?.getBoundingClientRect();
      if (!r || r.width <= SEPARATOR_WIDTH) return;
      setLeftPxLocal(pendingX - r.left);
    });
  };

  const handlePointerEnd = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    // Commit exactly once, on release, from the final pointer position.
    cancelPendingDragFrame();
    const rect = containerRef.current?.getBoundingClientRect();
    let finalRatio = dragRatio ?? ratio;
    const finalX = e.clientX ?? pendingClientXRef.current;
    if (rect && rect.width > SEPARATOR_WIDTH && contentW > 0 && finalX !== null && finalX !== undefined) {
      const clamped = Math.max(minLeft, Math.min(finalX - rect.left, maxLeft));
      finalRatio = clamped / contentW;
    }
    pendingClientXRef.current = null;
    setDragRatio(null);
    setDragging(false);
    onChangeRatio(finalRatio);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!canSplit) return;
    const step = e.shiftKey ? 48 : 16;
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      setLeftPx(clampedLeftPx - step);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      setLeftPx(clampedLeftPx + step);
    } else if (e.key === "Home") {
      e.preventDefault();
      setLeftPx(minLeft);
    } else if (e.key === "End") {
      e.preventDefault();
      setLeftPx(maxLeft);
    }
  };

  if (rightFullscreen || !canSplit) {
    return (
      <div ref={containerRef} className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
          {right}
        </div>
      </div>
    );
  }

  const cobalt = highlighted || dragging;

  return (
    <div
      ref={containerRef}
      data-testid="split-pane"
      className="flex min-h-0 min-w-0 flex-1 overflow-hidden"
    >
      <div
        className="flex min-h-0 min-w-0 shrink-0 flex-col overflow-hidden"
        style={{ width: `${clampedLeftPx}px` }}
      >
        {left}
      </div>

      {/* 8px hit strip with centered 1px rule and 18px 3-bar instrument grip */}
      <div
        role="separator"
        tabIndex={0}
        aria-orientation="vertical"
        aria-label="Resize workspace panes"
        aria-valuemin={minLeft}
        aria-valuemax={maxLeft}
        aria-valuenow={clampedLeftPx}
        aria-valuetext={`${Math.round((clampedLeftPx / Math.max(contentW, 1)) * 100)}% of workspace`}
        data-dragging={dragging}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerEnd}
        onPointerCancel={handlePointerEnd}
        onPointerEnter={() => setHighlighted(true)}
        onPointerLeave={() => setHighlighted(false)}
        onFocus={() => setHighlighted(true)}
        onBlur={() => setHighlighted(false)}
        onKeyDown={handleKeyDown}
        className="kt-split-divider relative flex w-[8px] shrink-0 cursor-col-resize touch-none items-center justify-center focus-visible:outline focus-visible:outline-2 focus-visible:outline-[var(--focus-ring)] focus-visible:outline-offset-[-2px]"
        style={{ backgroundColor: "var(--bg)" }}
      >
        {/* Soft cobalt aura while hovered / focused / dragged */}
        <span
          aria-hidden="true"
          className="pointer-events-none absolute inset-y-0 left-1/2 w-[11px] -translate-x-1/2"
          style={{
            background:
              "linear-gradient(to right, transparent, color-mix(in srgb, var(--accent) 18%, transparent), transparent)",
            opacity: dragging ? 1 : highlighted ? 0.7 : 0,
            transition: "opacity 150ms ease-out",
          }}
        />
        <span
          className="kt-split-rule"
          aria-hidden="true"
          style={{
            width: cobalt ? 2 : 1,
            backgroundColor: cobalt ? "var(--accent)" : undefined,
            boxShadow: cobalt ? "0 0 10px rgba(100,184,255,0.55)" : undefined,
            transition:
              "width 140ms ease-out, background-color 140ms ease-out, box-shadow 140ms ease-out",
          }}
        />
        <span
          className="kt-split-grip"
          aria-hidden="true"
          style={{
            color: cobalt ? "var(--accent)" : undefined,
            transition: "color 140ms ease-out",
          }}
        >
          <i />
          <i />
          <i />
        </span>
      </div>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {right}
      </div>
    </div>
  );
};
