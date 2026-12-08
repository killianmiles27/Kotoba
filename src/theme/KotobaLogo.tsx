import React from "react";
import type { ThemeLogoKind } from "./themeSchema";

interface KotobaLogoProps {
  size?: number;
  thinking?: boolean;
  onRail?: boolean;
  className?: string;
  logoOverride?: ThemeLogoKind;
}

/**
 * The small wren mark shares its silhouette with the desktop icon.
 */
export const KotobaLogo: React.FC<KotobaLogoProps> = ({
  size = 24,
  thinking = false,
  onRail = false,
  className = "",
}) => {
  const ink = onRail ? "var(--rail-ink)" : "var(--ink)";
  const ground = onRail ? "var(--rail-bg)" : "var(--bg)";

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 48 48"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      focusable="false"
      className={className}
      style={{
        flexShrink: 0,
        opacity: thinking ? 0.78 : 1,
        transition: "opacity 180ms ease-out",
      }}
    >
      <path
        d="M2 23l8-5c1-5 5-9 10-9 6-1 10 3 12 8l11-12c2-2 4-1 3 2l-4 17c0 9-7 15-17 15-8 0-15-4-16-13z"
        fill={ink}
      />
      <path
        d="m22 37-2 7h-5m15-7-1 7h5"
        stroke={ink}
        strokeWidth="2.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="17" cy="18" r="2.35" fill={ground} />
    </svg>
  );
};
