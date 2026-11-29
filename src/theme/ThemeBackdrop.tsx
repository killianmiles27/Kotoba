import React from "react";
import { SaturnAsciiCanvas, type BackdropMode } from "./SaturnAsciiCanvas";
import type { ThemeBackdropKind } from "./themeSchema";

interface ThemeBackdropProps {
  kind: ThemeBackdropKind;
  customBackdropCss?: string;
  mode: BackdropMode;
  inChat?: boolean;
  streaming?: boolean;
  conversationId?: string | null;
  turnCount?: number;
  artifactCount?: number;
}

/**
 * Bounded Backdrop Extension Slot.
 * Renders the active skin's ambient background behind Home & Chat while
 * respecting the user's `asciiMode` intensity (vivid / subtle / off) and
 * `prefers-reduced-motion`.
 */
export const ThemeBackdrop: React.FC<ThemeBackdropProps> = ({
  kind,
  customBackdropCss,
  mode,
  inChat = false,
  streaming = false,
  conversationId = null,
  turnCount = 0,
  artifactCount = 0,
}) => {
  if (mode === "off" || kind === "none") return null;

  if (kind === "saturn-ascii") {
    return (
      <SaturnAsciiCanvas
        mode={mode}
        inChat={inChat}
        streaming={streaming}
        conversationId={conversationId}
        turnCount={turnCount}
        artifactCount={artifactCount}
      />
    );
  }

  const intensity = mode === "vivid" ? (inChat ? 0.45 : 1) : inChat ? 0.25 : 0.55;

  if (kind === "meta-aurora") {
    // Single GPU-free radial-gradient wash — no blur filters, no animated
    // orbs. Just two soft Meta-Blue glows baked into one background layer.
    return (
      <div
        aria-hidden="true"
        data-testid="theme-backdrop-meta"
        className="pointer-events-none absolute inset-0 z-0 overflow-hidden select-none"
        style={{
          opacity: streaming ? Math.min(1, intensity + 0.15) : intensity,
          background:
            "radial-gradient(620px circle at 78% 16%, rgba(0, 130, 251, 0.16) 0%, rgba(123, 97, 255, 0.08) 45%, transparent 70%), " +
            "radial-gradient(540px circle at 16% 84%, rgba(34, 211, 238, 0.10) 0%, rgba(0, 100, 224, 0.06) 48%, transparent 72%)",
        }}
      />
    );
  }

  if (kind === "mistral-sunset") {
    // Super clean warm horizon glow along the bottom — no dot grid, no noise.
    return (
      <div
        aria-hidden="true"
        data-testid="theme-backdrop-mistral"
        className="pointer-events-none absolute inset-0 z-0 overflow-hidden select-none"
        style={{
          opacity: intensity,
          background:
            "radial-gradient(ellipse 90% 42% at 50% 102%, rgba(250, 80, 15, 0.10) 0%, rgba(255, 216, 0, 0.05) 45%, transparent 100%)",
        }}
      />
    );
  }

  if (kind === "corporate-grid") {
    // Completely clean boardroom canvas — no grid, no glow, no noise.
    return null;
  }

  if (kind === "gradient" && customBackdropCss) {
    return (
      <div
        aria-hidden="true"
        data-testid="theme-backdrop-custom"
        className="pointer-events-none absolute inset-0 z-0 select-none"
        style={{ background: customBackdropCss, opacity: intensity }}
      />
    );
  }

  return null;
};
