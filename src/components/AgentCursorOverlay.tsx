import React from "react";

interface AgentCursorOverlayProps {
  active: boolean;
  label?: string;
  mode?: "pointer" | "caret";
  variant?: string;
  accent?: string;
}

/**
 * Calm Wren editorial indicator shown along the top edge of a Studio or Browser
 * while the AI is actively editing or driving it — replaces the fake gliding cursor.
 */
export const AgentCursorOverlay: React.FC<AgentCursorOverlayProps> = ({
  active,
  label = "Kotoba is editing",
}) => {
  if (!active) return null;
  return (
    <div
      aria-live="polite"
      className="pointer-events-none absolute inset-x-0 top-0 z-20 flex flex-col"
    >
      <div className="kt-stream-rule w-full" />
      <div className="flex justify-end px-3 pt-1.5">
        <span
          className="rounded px-2 py-0.5 text-[11px] font-medium"
          style={{
            backgroundColor: "var(--surface)",
            color: "var(--accent)",
            border: "1px solid var(--border-strong)",
          }}
        >
          {label}
        </span>
      </div>
    </div>
  );
};
