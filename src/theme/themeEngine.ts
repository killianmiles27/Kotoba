import type { ColorMode } from "../lib/types";
import { BUILTIN_THEMES, WREN_DEFAULT_THEME } from "./builtinThemes";
import { validateThemeManifest, type ThemeExtensionManifest } from "./themeSchema";

const DYNAMIC_STYLE_ID = "kotoba-theme-extension-vars";

/**
 * Resolves the active theme manifest from built-in + user-installed themes.
 * Always falls back cleanly to `WREN_DEFAULT_THEME` if an ID is missing.
 */
export function resolveThemeManifest(
  themeId: string,
  customThemes: ThemeExtensionManifest[],
): ThemeExtensionManifest {
  return BUILTIN_THEMES.find((theme) => theme.id === themeId)
    ?? customThemes.find((theme) => theme.id === themeId)
    ?? WREN_DEFAULT_THEME;
}

/**
 * Parses a persisted JSON array of custom theme extensions safely,
 * skipping any corrupted entries without throwing.
 */
export function parseCustomThemesJson(raw: string | undefined): ThemeExtensionManifest[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    const valid: ThemeExtensionManifest[] = [];
    for (const item of parsed) {
      const res = validateThemeManifest(item);
      if (res.ok && res.manifest) {
        valid.push(res.manifest);
      }
    }
    return valid;
  } catch {
    return [];
  }
}

export function getThemePalette(manifest: ThemeExtensionManifest, mode: ColorMode) {
  const palette = manifest.tokens[mode];
  return Object.keys(palette).length > 0 ? palette : manifest.tokens[mode === "light" ? "dark" : "light"];
}

/** Builds the scoped override stylesheet text for a manifest + mode. */
function buildThemeCss(manifest: ThemeExtensionManifest, colorMode: ColorMode): string {
  if (manifest.id === WREN_DEFAULT_THEME.id) {
    // Wren tokens live directly in src/index.css :root / [data-color-mode] for zero FOUC.
    return "";
  }
  const lines: string[] = [];
  for (const [key, value] of Object.entries(getThemePalette(manifest, colorMode))) {
    if (value) lines.push(`  --${key}: ${value};`);
  }

  if (manifest.fonts?.ui) lines.push(`  --font-ui: ${manifest.fonts.ui};`);
  if (manifest.fonts?.serif) lines.push(`  --font-serif: ${manifest.fonts.serif};`);
  if (manifest.fonts?.mono) lines.push(`  --font-mono: ${manifest.fonts.mono};`);

  const g = manifest.geometry;
  if (g?.radiusControl) lines.push(`  --radius-control: ${g.radiusControl};`);
  if (g?.radiusCard) lines.push(`  --radius-card: ${g.radiusCard};`);
  if (g?.radiusModal) lines.push(`  --radius-modal: ${g.radiusModal};`);
  if (g?.radiusPill) lines.push(`  --radius-pill: ${g.radiusPill};`);

  if (lines.length === 0) return "";
  return `:root[data-theme="${manifest.id}"][data-color-mode="${colorMode}"] {\n${lines.join("\n")}\n}`;
}

let lastAppliedManifest: ThemeExtensionManifest | null = null;
let lastAppliedMode: ColorMode | null = null;
let lastAppliedCss: string | null = null;
const cssCache = new WeakMap<ThemeExtensionManifest, Map<string, string>>();

function setData(root: HTMLElement, key: string, value: string) {
  if (root.dataset[key] !== value) root.dataset[key] = value;
}

/**
 * Applies a theme extension + color mode to `document.documentElement`.
 * Zero remote network requests (airgap-safe).
 */
export function applyThemeExtension(
  manifest: ThemeExtensionManifest,
  colorMode: ColorMode,
): void {
  if (typeof document === "undefined") return;
  if (manifest === lastAppliedManifest && colorMode === lastAppliedMode) return;
  lastAppliedManifest = manifest;
  lastAppliedMode = colorMode;

  const cacheKey = `${manifest.id}|${colorMode}`;
  let css = cssCache.get(manifest)?.get(cacheKey);
  if (css === undefined) {
    css = buildThemeCss(manifest, colorMode);
    let perManifest = cssCache.get(manifest);
    if (!perManifest) {
      perManifest = new Map();
      cssCache.set(manifest, perManifest);
    }
    perManifest.set(cacheKey, css);
  }

  let styleEl = document.getElementById(DYNAMIC_STYLE_ID) as HTMLStyleElement | null;
  if (!styleEl && css) {
    styleEl = document.createElement("style");
    styleEl.id = DYNAMIC_STYLE_ID;
    document.head.appendChild(styleEl);
  }
  if (styleEl && (css !== lastAppliedCss || styleEl.textContent !== css)) {
    styleEl.textContent = css;
    lastAppliedCss = css;
  }

  const root = document.documentElement;
  root.style.colorScheme = colorMode;
  setData(root, "theme", manifest.id);
  setData(root, "colorMode", colorMode);
}

/** Triggers a browser download of a portable `.kotoba-theme.json` file. */
export function downloadThemeManifest(manifest: ThemeExtensionManifest): void {
  const exportable: ThemeExtensionManifest = {
    ...manifest,
    builtin: false,
  };
  const json = JSON.stringify(exportable, null, 2);
  const blob = new Blob([json], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `${manifest.id}.kotoba-theme.json`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}
