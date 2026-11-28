import type { ColorMode } from "../lib/types";
import { BUILTIN_THEMES, APSIS_DEFAULT_THEME } from "./builtinThemes";
import { validateThemeManifest, type ThemeExtensionManifest } from "./themeSchema";

const DYNAMIC_STYLE_ID = "apsis-theme-extension-vars";
const DYNAMIC_FONT_PREFIX = "apsis-theme-font-";

/**
 * Resolves the active theme manifest from built-in + user-installed themes.
 * Always falls back cleanly to `APSIS_DEFAULT_THEME` if an ID is missing.
 */
export function resolveThemeManifest(
  themeId: string,
  customThemes: ThemeExtensionManifest[],
): ThemeExtensionManifest {
  const all = [...BUILTIN_THEMES, ...customThemes];
  return all.find((t) => t.id === themeId) ?? APSIS_DEFAULT_THEME;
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

type Ric = (cb: () => void, o?: { timeout: number }) => number;
function whenIdle(cb: () => void, timeout: number) {
  const ric = (globalThis as { requestIdleCallback?: Ric }).requestIdleCallback;
  if (ric) ric(cb, { timeout });
  else setTimeout(cb, Math.min(timeout, 200));
}

/** First family name of a CSS font-family list, e.g. `"Archivo", sans` -> `Archivo`. */
function firstFamily(stack: string | undefined): string | null {
  if (!stack) return null;
  const first = stack.split(",")[0]?.trim().replace(/^["']|["']$/g, "");
  return first || null;
}

/**
 * Injects a theme's Google Fonts stylesheet (once). Returns the `<link>`.
 * Stylesheets only declare `@font-face`; font files download on first use
 * or when `warmFontFiles` asks for them.
 */
function injectFontLink(manifest: ThemeExtensionManifest): HTMLLinkElement | null {
  const url = manifest.fonts?.googleFontsUrl;
  if (!url) return null;
  const linkId = `${DYNAMIC_FONT_PREFIX}${manifest.id}`;
  const existing = document.getElementById(linkId) as HTMLLinkElement | null;
  if (existing) return existing;
  const link = document.createElement("link");
  link.id = linkId;
  link.rel = "stylesheet";
  link.href = url;
  document.head.appendChild(link);
  return link;
}

/**
 * Downloads a theme's UI/serif font files without using them, so a later
 * theme switch lays out once with the real fonts instead of laying out with
 * fallbacks and then doing a second full-tree recalc + relayout on swap.
 */
const warmedFonts = new Set<string>();
function warmFontFiles(manifest: ThemeExtensionManifest, link: HTMLLinkElement) {
  if (warmedFonts.has(manifest.id) || !document.fonts?.load) return;
  warmedFonts.add(manifest.id);
  const run = () => {
    const ui = firstFamily(manifest.fonts?.ui);
    const serif = firstFamily(manifest.fonts?.serif);
    const specs: string[] = [];
    if (ui) specs.push(`400 16px "${ui}"`, `600 16px "${ui}"`);
    if (serif) specs.push(`400 16px "${serif}"`);
    for (const spec of specs) document.fonts.load(spec).catch(() => {});
  };
  if (link.sheet) run();
  else link.addEventListener("load", run, { once: true });
}

/**
 * Ensures the active theme's Google Fonts stylesheet is in `<head>`.
 * Injected synchronously (before the token/attribute flip) so the new sheet
 * lands in the same style recalc as the theme change instead of forcing a
 * second full-document recalc a few hundred ms later.
 */
function ensureThemeFontLoaded(manifest: ThemeExtensionManifest) {
  if (typeof document === "undefined") return;
  injectFontLink(manifest);
}

/**
 * Once per session, at idle, pre-warms the fonts of every built-in theme so
 * switching to Mistral / Muse / Corporate never pays a font-swap relayout.
 */
let prewarmScheduled = false;
function schedulePrewarmBuiltinFonts() {
  if (prewarmScheduled || typeof document === "undefined") return;
  prewarmScheduled = true;
  whenIdle(() => {
    for (const m of BUILTIN_THEMES) {
      if (!m.fonts?.googleFontsUrl) continue;
      const link = injectFontLink(m);
      if (link) warmFontFiles(m, link);
    }
  }, 4000);
}

/** Builds the scoped override stylesheet text for a manifest + mode. */
function buildThemeCss(manifest: ThemeExtensionManifest, colorMode: ColorMode): string {
  const lines: string[] = [];
  const palette = colorMode === "light" ? manifest.tokens.light : manifest.tokens.dark;
  const fallbackPalette = colorMode === "light" ? manifest.tokens.dark : manifest.tokens.light;

  // Apply explicit tokens for active mode (or fall back to the other mode if only one was defined)
  const effectivePalette =
    Object.keys(palette).length > 0 ? palette : fallbackPalette;

  for (const [key, value] of Object.entries(effectivePalette)) {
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
  if (g?.glassBlur) lines.push(`  --glass-blur: ${g.glassBlur};`);

  if (lines.length === 0) return "";
  return `:root[data-theme="${manifest.id}"][data-color-mode="${colorMode}"] {\n${lines.join("\n")}\n}`;
}

let lastAppliedManifest: ThemeExtensionManifest | null = null;
let lastAppliedMode: ColorMode | null = null;
let lastAppliedCss: string | null = null;
/** Built override CSS keyed by manifest object (custom drafts get fresh objects). */
const cssCache = new WeakMap<ThemeExtensionManifest, Map<string, string>>();

/** Sets a dataset attribute only when it changes (avoids needless style invalidation). */
function setData(root: HTMLElement, key: string, value: string) {
  if (root.dataset[key] !== value) root.dataset[key] = value;
}

/**
 * Applies a theme extension + color mode to `document.documentElement` by:
 * 1. Setting `data-theme`, `data-color-mode`, `data-composer-rim`, `data-header-accent`
 * 2. Injecting a scoped `<style id="apsis-theme-extension-vars">` overriding only
 *    the tokens, fonts, and geometry defined by the active manifest.
 *    Switching back to `apsis` removes overrides cleanly.
 * No-op when the same manifest + mode is already applied.
 */
export function applyThemeExtension(
  manifest: ThemeExtensionManifest,
  colorMode: ColorMode,
): void {
  if (typeof document === "undefined") return;
  if (manifest === lastAppliedManifest && colorMode === lastAppliedMode) return;
  lastAppliedManifest = manifest;
  lastAppliedMode = colorMode;

  // Font sheet first: it joins the same recalc as the token/attribute flip.
  ensureThemeFontLoaded(manifest);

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
  if (!styleEl) {
    styleEl = document.createElement("style");
    styleEl.id = DYNAMIC_STYLE_ID;
    document.head.appendChild(styleEl);
  }
  // Write the stylesheet before flipping attributes so the browser does a
  // single style recalc with the final tokens in place.
  if (css !== lastAppliedCss || styleEl.textContent !== css) {
    styleEl.textContent = css;
    lastAppliedCss = css;
  }

  const root = document.documentElement;
  // colorScheme drives the native I-beam / caret color in WebView2 & browsers:
  // without it the OS cursor stays inverted (white on white / black on black).
  root.style.colorScheme = colorMode;
  // In Tauri, also push the theme to the native window so Windows WebView2
  // updates its I-beam cursor color to match light/dark mode.
  if ((window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== undefined) {
    import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) => getCurrentWindow().setTheme(colorMode))
      .catch(() => {});
  }
  setData(root, "theme", manifest.id);
  setData(root, "colorMode", colorMode);
  setData(root, "composerRim", manifest.slots?.composerRim ?? "prismatic");
  setData(root, "headerAccent", manifest.slots?.headerAccent ?? "none");

  schedulePrewarmBuiltinFonts();
}

/** Triggers a browser download of a portable `.apsis-theme.json` file. */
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
  a.download = `${manifest.id}.apsis-theme.json`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}
