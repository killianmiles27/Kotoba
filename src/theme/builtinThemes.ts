import type { ThemeExtensionManifest } from "./themeSchema";

/**
 * Built-in Acetate Tab Binder Theme.
 * Daylight Milk-Acetate in light mode, Night Slate Binder in dark mode,
 * anchored by the 7-hue Studio Section Wheel (Ultramarine, Teal, Chrome Amber,
 * Grass, Violet, Sienna, Oxide Orange).
 * Fonts are bundled offline via @fontsource-variable packages (see main.tsx).
 */
export const ACETATE_BINDER_THEME: ThemeExtensionManifest = {
  schemaVersion: 1,
  id: "acetate-binder",
  name: "Acetate Binder",
  author: "Kotoba",
  version: "3.0.0",
  description:
    "Crisp milk-acetate sheets in light mode, deep night-slate in dark mode (widened elevation ladder + specular top highlight), offline Plus Jakarta Sans / Source Serif 4 / JetBrains Mono, and a tactile 7-hue stepped studio tab rail.",
  builtin: true,
  swatches: ["#F6F8FC", "#2456B8", "#0D9488", "#EA580C"],
  slots: {
    backdrop: "none",
    logo: "corporate-mark",
    mascot: "none",
    cursor: "default",
    composerRim: "clean",
    headerAccent: "none",
  },
  fonts: {
    ui: '"Plus Jakarta Sans Variable", "Plus Jakarta Sans", "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif',
    serif: '"Source Serif 4 Variable", "Source Serif 4", "Iowan Old Style", Georgia, "Times New Roman", serif',
    mono: '"JetBrains Mono Variable", "JetBrains Mono", "Cascadia Mono", Consolas, monospace',
  },
  geometry: {
    radiusControl: "7px",
    radiusCard: "11px",
    radiusModal: "13px",
    radiusPill: "999px",
    glassBlur: "0px",
  },
  tokens: {
    light: {
      bg: "#f6f8fc",
      "bg-rail": "#eef2f8",
      "bg-elevated": "#ffffff",
      surface: "#ffffff",
      "surface-solid": "#ffffff",
      "surface-2": "#edf1f8",
      "surface-hover": "#e3e9f4",
      "rail-bg": "#eef2f8",
      "rail-surface": "#ffffff",
      "rail-hover": "#e3e9f4",
      "rail-active": "#d9e3f5",
      "rail-border": "rgba(17, 24, 39, 0.10)",
      "rail-ink": "#111827",
      "rail-ink-secondary": "#3f4b61",
      "rail-muted": "#525f76",
      "rail-accent": "#2456b8",
      border: "rgba(17, 24, 39, 0.11)",
      "border-strong": "rgba(17, 24, 39, 0.22)",
      ink: "#111827",
      "ink-secondary": "#3f4b61",
      muted: "#58657c",
      accent: "#2456b8",
      "accent-hover": "#1d4699",
      "accent-btn": "#2456b8",
      "accent-btn-hover": "#1d4699",
      "accent-btn-active": "#16377a",
      "accent-btn-ink": "#ffffff",
      "focus-ring": "#2456b8",
      "code-bg": "#edf1f8",
      "composer-tools": "#f7f9fd",
    },
    dark: {
      // Widened Night Slate elevation ladder: deep rail -> calm slate paper
      // -> layered sheets with headroom for the specular top highlight.
      bg: "#131824",
      "bg-rail": "#0d111a",
      "bg-elevated": "#1d2538",
      surface: "#1a2132",
      "surface-solid": "#1a2132",
      "surface-2": "#232c41",
      "surface-hover": "#2b3650",
      "rail-bg": "#0d111a",
      "rail-surface": "#161d2c",
      "rail-hover": "#1d2538",
      "rail-active": "#232c41",
      "rail-border": "rgba(226, 234, 250, 0.09)",
      "rail-ink": "#edf2fa",
      "rail-ink-secondary": "#b4c0d4",
      "rail-muted": "#8a99b2",
      "rail-accent": "#6ea0ff",
      border: "rgba(226, 234, 250, 0.09)",
      "border-strong": "rgba(226, 234, 250, 0.17)",
      ink: "#edf2fa",
      "ink-secondary": "#b4c0d4",
      muted: "#8a99b2",
      accent: "#6ea0ff",
      "accent-hover": "#90b7ff",
      "accent-btn": "#2558c4",
      "accent-btn-hover": "#2e66dc",
      "accent-btn-active": "#1e49a6",
      "accent-btn-ink": "#ffffff",
      "focus-ring": "#6ea0ff",
      "code-bg": "#0d111a",
      "composer-tools": "#161d2c",
    },
  },
};

/** Legacy aliases preserved for internal imports & property tests. */
export const WREN_DEFAULT_THEME: ThemeExtensionManifest = ACETATE_BINDER_THEME;
export const APSIS_DEFAULT_THEME: ThemeExtensionManifest = ACETATE_BINDER_THEME;

export const BUILTIN_THEMES: ThemeExtensionManifest[] = [ACETATE_BINDER_THEME];
