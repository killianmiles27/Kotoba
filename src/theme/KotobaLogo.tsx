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
 * Wren Editorial Ink Mark — refined cobalt silhouette inspired by woodblock
 * bird/quill engraving. Crisp monochrome ink with zero gradients or neon.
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
      viewBox="0 0 24 24"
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
      {/* Perched wren silhouette in deep cobalt engraving ink */}
      <path
        d="M4.5 17.5C7.6 16.8 10.6 14.3 12.7 10.2C13.6 8.4 15.1 7.2 17 7.1C18.3 7.0 19.3 7.6 20 8.5L21.5 8.8L20.1 9.8C19.8 11.4 19.0 13.0 17.8 14.3C15.9 16.3 13.3 17.6 10.0 18.0L7.2 19.8L6.2 18.7L8.1 17.7C6.8 17.8 5.6 17.7 4.5 17.5Z"
        fill={ink}
      />
      <path
        d="M11.6 17.7L11.2 20.5M14.0 16.9L14.5 20.5M9.8 20.5H16.2"
        stroke={ink}
        strokeWidth="1.25"
        strokeLinecap="round"
      />
      <circle cx="17.4" cy="8.9" r="0.85" fill={ground} />
    </svg>
  );
};
