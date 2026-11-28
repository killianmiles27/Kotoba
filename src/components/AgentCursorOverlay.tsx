import React from "react";
import { useKotobaStore } from "../lib/store";
import { resolveThemeManifest } from "../theme/themeEngine";

interface AgentCursorOverlayProps {
  active: boolean;
  label?: string;
  variant?: "pointer" | "caret";
}

/**
 * Live AI presence cursor overlay across Studios & Browser.
 * Adapts automatically to the active theme's `slots.cursor`:
 *  - `default` / `corporate-arrow`: crisp geometric pointer
 *  - `mistral-paw`: animated pixel-art cat paw with toe beans
 *  - `meta-orb`: luminous iridescent Meta AI ring reticle
 */
export const AgentCursorOverlay: React.FC<AgentCursorOverlayProps> = ({
  active,
  label,
  variant = "pointer",
}) => {
  const themeId = useKotobaStore((s) => s.theme);
  const customThemes = useKotobaStore((s) => s.customThemes);

  if (!active) return null;

  const manifest = resolveThemeManifest(themeId, customThemes);
  const cursorKind = manifest.slots?.cursor ?? "default";
  const agentName = manifest.identity?.agentName ?? "Apsis";
  const displayLabel = label && label !== agentName && label !== "Apsis" ? label : null;

  if (variant === "caret") {
    return (
      <div
        data-testid="agent-cursor-overlay"
        data-cursor-kind={cursorKind}
        aria-live="polite"
        className="pointer-events-none absolute left-[56px] top-[72px] z-30 select-none"
      >
        <div className="kt-agent-caret-glide flex items-start">
          <span
            className="mt-[2px] block h-[22px] w-[2px] shrink-0"
            style={{ backgroundColor: "var(--presence)" }}
            aria-hidden="true"
          />
          <span
            className="ml-[4px] inline-flex h-[20px] items-center gap-[5px] px-[6px] text-[11px] leading-[16px] font-semibold whitespace-nowrap"
            style={{
              borderRadius: "var(--radius-control, 4px)",
              backgroundColor: "var(--presence)",
              color: "var(--presence-ink)",
              boxShadow: "var(--shadow-floating)",
            }}
          >
            <span>{agentName}</span>
            {displayLabel && <span className="font-normal opacity-90">· {displayLabel}</span>}
          </span>
        </div>
      </div>
    );
  }

  return (
    <div
      data-testid="agent-cursor-overlay"
      data-cursor-kind={cursorKind}
      aria-live="polite"
      className="pointer-events-none absolute inset-0 z-30 overflow-hidden select-none"
    >
      <div className="kt-agent-pointer-glide absolute left-[24%] top-[28%] flex items-start">
        {cursorKind === "mistral-paw" ? (
          /* Animated pixel-art cat paw cursor: crisp espresso outline,
             sunset-orange fur, and cute pink toe beans. */
          <svg
            width="28"
            height="28"
            viewBox="0 0 16 16"
            fill="none"
            shapeRendering="crispEdges"
            xmlns="http://www.w3.org/2000/svg"
            aria-hidden="true"
            className="mistral-paw-cursor shrink-0"
          >
            {/* Crisp espresso-dark pixel outline (#2A1E17) */}
            <rect x="3" y="0" width="3" height="4" fill="#2A1E17" />
            <rect x="10" y="0" width="3" height="4" fill="#2A1E17" />
            <rect x="1" y="3" width="3" height="4" fill="#2A1E17" />
            <rect x="12" y="3" width="3" height="4" fill="#2A1E17" />
            <rect x="3" y="6" width="10" height="7" fill="#2A1E17" />
            <rect x="4" y="12" width="8" height="3" fill="#2A1E17" />
            {/* Sunset-orange fur with gold highlight + cream wrist */}
            <rect x="4" y="7" width="8" height="5" fill="#FF8205" />
            <rect x="4" y="7" width="8" height="1" fill="#FFAF00" />
            <rect x="4" y="10" width="1" height="2" fill="#FA500F" />
            <rect x="10" y="10" width="1" height="2" fill="#FA500F" />
            <rect x="5" y="13" width="6" height="1" fill="#FFF8E0" />
            {/* Cute pink toe beans (#FF9EB5) with 1px dark gap */}
            <rect x="4" y="1" width="1" height="2" fill="#FF9EB5" />
            <rect x="11" y="1" width="1" height="2" fill="#FF9EB5" />
            <rect x="2" y="4" width="1" height="2" fill="#FF9EB5" />
            <rect x="13" y="4" width="1" height="2" fill="#FF9EB5" />
            {/* Main center paw pad: pink with cream shine */}
            <rect x="6" y="8" width="4" height="3" fill="#FF9EB5" />
            <rect x="7" y="8" width="1" height="1" fill="#FFF8E0" />
            <rect x="7" y="11" width="2" height="1" fill="#FA500F" />
          </svg>
        ) : cursorKind === "meta-orb" ? (
          /* Luminous iridescent Meta AI ring reticle */
          <svg
            width="22"
            height="22"
            viewBox="0 0 22 22"
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
            aria-hidden="true"
            className="shrink-0"
          >
            <defs>
              <linearGradient id="meta-cursor-grad" x1="2" y1="2" x2="20" y2="20">
                <stop offset="0%" stopColor="#0064E0" />
                <stop offset="50%" stopColor="#8B5CF6" />
                <stop offset="100%" stopColor="#22D3EE" />
              </linearGradient>
            </defs>
            <circle cx="11" cy="11" r="7.5" stroke="url(#meta-cursor-grad)" strokeWidth="2.8" />
            <circle cx="11" cy="11" r="2.2" fill="#FFFFFF" />
          </svg>
        ) : (
          <svg
            width="18"
            height="18"
            viewBox="0 0 18 18"
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
            aria-hidden="true"
            className="shrink-0"
          >
            <path
              d="M2.5 2L7.2 15.5L9.7 9.8L15.5 7.3L2.5 2Z"
              fill="var(--presence)"
              stroke="var(--presence-ink)"
              strokeWidth="1.25"
              strokeLinejoin="miter"
            />
          </svg>
        )}
        <span
          className="ml-[5px] mt-[12px] inline-flex h-[22px] items-center gap-[5px] px-[8px] text-[11px] leading-[16px] font-semibold whitespace-nowrap"
          style={{
            borderRadius: cursorKind === "meta-orb" ? "999px" : "var(--radius-control, 4px)",
            backgroundColor: "var(--presence)",
            color: "var(--presence-ink)",
            boxShadow: "var(--shadow-floating)",
          }}
        >
          <span>{agentName}</span>
          {displayLabel && <span className="font-normal opacity-90">· {displayLabel}</span>}
        </span>
      </div>
    </div>
  );
};
