import React, { useId } from "react";
import { useKotobaStore } from "../lib/store";
import { resolveThemeManifest } from "./themeEngine";
import type { ThemeLogoKind } from "./themeSchema";

interface KotobaLogoProps {
  size?: number;
  thinking?: boolean;
  onRail?: boolean;
  className?: string;
  /** Optional explicit override used in the Themes Gallery preview cards */
  logoOverride?: ThemeLogoKind;
}

/**
 * Theme-aware Brand Mark Slot.
 * Automatically renders the active skin's native emblem (Apsis Orbital Saturn,
 * Meta AI Iridescent Ring, Mistral 5-Band Pixel M, or Executive Monogram)
 * while preserving the exact `KotobaLogo` API for every caller.
 */
export const KotobaLogo: React.FC<KotobaLogoProps> = ({
  size = 24,
  thinking = false,
  onRail = false,
  className = "",
  logoOverride,
}) => {
  const themeId = useKotobaStore((s) => s.theme);
  const customThemes = useKotobaStore((s) => s.customThemes);
  const gradId = useId();

  const logoKind: ThemeLogoKind =
    logoOverride ?? resolveThemeManifest(themeId, customThemes).slots?.logo ?? "saturn";

  if (logoKind === "meta-ring") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
        focusable="false"
        className={`${thinking ? "animate-spin" : ""} ${className}`}
        style={{
          flexShrink: 0,
          animationDuration: thinking ? "3.2s" : undefined,
        }}
      >
        <defs>
          <linearGradient id={gradId} x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#0064E0" />
            <stop offset="35%" stopColor="#0091FF" />
            <stop offset="68%" stopColor="#8B5CF6" />
            <stop offset="100%" stopColor="#22D3EE" />
          </linearGradient>
        </defs>
        <circle
          cx="12"
          cy="12"
          r="8.2"
          stroke={`url(#${gradId})`}
          strokeWidth="3.2"
        />
        <circle
          cx="12"
          cy="12"
          r="8.2"
          stroke="#FFFFFF"
          strokeWidth="0.7"
          strokeOpacity="0.28"
        />
      </svg>
    );
  }

  if (logoKind === "mistral-m") {
    // Authentic Mistral 5-band pixel M in their exact sunset spectrum
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 14 14"
        fill="none"
        shapeRendering="crispEdges"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
        focusable="false"
        className={className}
        style={{ flexShrink: 0 }}
      >
        {/* Row 1 — Sunshine Yellow */}
        <rect x="1" y="2" width="2" height="2" fill="#FFD800" />
        <rect x="11" y="2" width="2" height="2" fill="#FFD800" />
        {/* Row 2 — Gold */}
        <rect x="1" y="4" width="4" height="2" fill="#FFAF00" />
        <rect x="9" y="4" width="4" height="2" fill="#FFAF00" />
        {/* Row 3 — Tangerine */}
        <rect x="1" y="6" width="12" height="2" fill="#FF8205" />
        {/* Row 4 — Mistral Orange */}
        <rect x="1" y="8" width="2" height="2" fill="#FA500F" />
        <rect x="5" y="8" width="4" height="2" fill="#FA500F" />
        <rect x="11" y="8" width="2" height="2" fill="#FA500F" />
        {/* Row 5 — Deep Red-Orange feet */}
        <rect x="0" y="10" width="4" height="2" fill="#E10500" />
        <rect x="5" y="10" width="4" height="2" fill="#E10500" />
        <rect x="10" y="10" width="4" height="2" fill="#E10500" />
      </svg>
    );
  }

  if (logoKind === "corporate-mark") {
    const primary = onRail ? "var(--rail-accent)" : "var(--accent)";
    const ink = onRail ? "var(--rail-ink)" : "var(--ink)";
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
        focusable="false"
        className={className}
        style={{ flexShrink: 0 }}
      >
        <rect
          x="3"
          y="3"
          width="18"
          height="18"
          rx="4"
          stroke={primary}
          strokeWidth="1.75"
        />
        <path
          d="M8 16.5L12 7.5L16 16.5"
          stroke={ink}
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path
          d="M9.7 13.4H14.3"
          stroke={primary}
          strokeWidth="1.6"
          strokeLinecap="round"
        />
      </svg>
    );
  }

  // Default: Apsis Orbital Saturn Mark
  const ringColor = onRail ? "var(--rail-accent)" : "var(--accent)";
  const nodeColor = thinking ? "var(--presence)" : "var(--presence-cyan, #67d5f7)";
  const bandColor = onRail ? "var(--rail-ink)" : "var(--ink)";

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      focusable="false"
      className={className}
      style={{ flexShrink: 0 }}
    >
      <path
        d="M3.2 8.2C2.3 6.3 5.7 5.2 10.6 6.2"
        stroke={ringColor}
        strokeWidth="1.6"
        strokeLinecap="round"
        opacity="0.7"
      />
      <path d="M8.5 8.5H15.5" stroke={bandColor} strokeWidth="1.6" strokeLinecap="round" opacity="0.7" />
      <path d="M6.8 11.2H17.2" stroke={bandColor} strokeWidth="1.8" strokeLinecap="round" />
      <path d="M7.2 14H16.8" stroke={bandColor} strokeWidth="1.7" strokeLinecap="round" opacity="0.9" />
      <path d="M9.2 16.6H14.8" stroke={bandColor} strokeWidth="1.5" strokeLinecap="round" opacity="0.65" />
      <path
        d="M3.2 8.2C1.9 10.2 6.2 13.7 12.2 15.8C17.8 17.8 21.6 17.7 21.1 15.6C20.8 14.3 19.3 12.8 17.2 11.6"
        stroke={ringColor}
        strokeWidth="1.7"
        strokeLinecap="round"
      />
      <circle cx="20.4" cy="15.8" r="1.5" fill={nodeColor} />
    </svg>
  );
};
