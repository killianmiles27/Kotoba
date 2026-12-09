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
 * Unified v1.0 Kotoba Acetate Tab Binder emblem — matches public/kotoba-icon.svg
 * and src-tauri/icons/*, with the binder board tinted by the active studio hue.
 */
export const KotobaLogo: React.FC<KotobaLogoProps> = ({
  size = 24,
  thinking = false,
  className = "",
}) => {
  const board = "var(--binder-board, var(--accent))";

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 32 32"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      focusable="false"
      className={className}
      style={{
        flexShrink: 0,
        opacity: thinking ? 0.72 : 1,
        transition: "opacity 160ms ease-out",
      }}
    >
      <rect x="1.5" y="1.5" width="29" height="29" rx="7.5" fill={board} />
      <rect x="4.8" y="4.8" width="19.2" height="22.4" rx="3.4" fill="#F6F8FC" />
      <circle cx="9.2" cy="11.2" r="2.1" fill={board} />
      <circle cx="9.2" cy="20.8" r="2.1" fill={board} />
      <rect x="13.8" y="8.8" width="7.2" height="2" rx="1" fill="#111827" />
      <rect x="13.8" y="12.2" width="5.2" height="1.6" rx="0.8" fill="#475569" fillOpacity="0.55" />
      <rect x="13.8" y="18.4" width="7.2" height="2" rx="1" fill={board} />
      <rect x="13.8" y="21.8" width="4.8" height="1.6" rx="0.8" fill="#475569" fillOpacity="0.45" />
      <path d="M24 6.6h2.6a1.8 1.8 0 0 1 1.8 1.8v3.4a1.8 1.8 0 0 1-1.8 1.8H24V6.6z" fill="#0D9488" />
      <path d="M24 14.2h2.2a1.8 1.8 0 0 1 1.8 1.8v2.8a1.8 1.8 0 0 1-1.8 1.8H24v-6.4z" fill="#E5B526" />
      <path d="M24 21.2h1.8a1.8 1.8 0 0 1 1.8 1.8v1.8a1.8 1.8 0 0 1-1.8 1.8H24v-5.4z" fill="#EA580C" />
    </svg>
  );
};
