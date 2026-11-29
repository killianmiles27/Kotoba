/**
 * Apsis Theme Extension Manifest Schema (v1)
 *
 * Portable `.apsis-theme.json` format that allows users and community authors
 * to create, share, download, and install skins without modifying app code or
 * breaking future features. Every skin maps strictly onto semantic CSS tokens
 * plus five bounded, opt-in visual slots.
 */

export type ThemeBackdropKind =
  | "saturn-ascii"
  | "meta-aurora"
  | "mistral-sunset"
  | "corporate-grid"
  | "gradient"
  | "none";

export type ThemeLogoKind =
  | "saturn"
  | "meta-ring"
  | "mistral-m"
  | "corporate-mark";

export type ThemeMascotKind = "none" | "mistral-cat" | "raccoon-pet";

export type ThemeCursorKind =
  | "default"
  | "mistral-paw"
  | "meta-orb"
  | "corporate-arrow";

export type ThemeComposerRimKind =
  | "prismatic"
  | "meta-iridescent"
  | "mistral-sunset"
  | "clean";

export type ThemeHeaderAccentKind =
  | "none"
  | "mistral-stripe"
  | "meta-glow"
  | "corporate-rule";

/**
 * Semantic color token palette for one color mode (dark or light).
 * Every key maps 1:1 to a `--<key>` CSS custom property on `:root`.
 * Partial palettes are allowed in custom extensions — omitted tokens
 * cleanly inherit from the base Apsis defaults so future tokens never break.
 */
export interface ThemeTokenPalette {
  "rail-bg"?: string;
  "rail-surface"?: string;
  "rail-hover"?: string;
  "rail-active"?: string;
  "rail-border"?: string;
  "rail-ink"?: string;
  "rail-ink-secondary"?: string;
  "rail-muted"?: string;
  "rail-accent"?: string;

  bg?: string;
  "bg-rail"?: string;
  "bg-elevated"?: string;
  surface?: string;
  "surface-solid"?: string;
  "surface-2"?: string;
  "surface-hover"?: string;
  "accent-soft"?: string;

  "preview-paper"?: string;
  "preview-doc"?: string;
  "preview-slides"?: string;
  "preview-sheet"?: string;
  "preview-design"?: string;
  "preview-whiteboard"?: string;

  border?: string;
  "border-strong"?: string;

  ink?: string;
  "ink-secondary"?: string;
  muted?: string;

  accent?: string;
  "accent-hover"?: string;
  "accent-btn"?: string;
  "accent-btn-hover"?: string;
  "accent-btn-active"?: string;
  "accent-btn-ink"?: string;
  "focus-ring"?: string;

  presence?: string;
  "presence-cyan"?: string;
  "presence-mint"?: string;
  "presence-soft"?: string;
  "presence-ink"?: string;

  "studio-doc"?: string;
  "studio-slides"?: string;
  "studio-sheet"?: string;
  "studio-design"?: string;
  "studio-whiteboard"?: string;

  danger?: string;
  "danger-bg"?: string;
  success?: string;
  warning?: string;

  "code-bg"?: string;
  "canvas-grid"?: string;
  "composer-tools"?: string;
  "doc-stage"?: string;
  "chat-scrim"?: string;

  "shadow-floating"?: string;
  "shadow-sheet"?: string;
  "modal-scrim"?: string;
}

export interface ThemeGeometry {
  /** Primary control radius (buttons, inputs, sidebar rows). Default: 6px */
  radiusControl?: string;
  /** Card / composer / popover radius. Default: 12px */
  radiusCard?: string;
  /** Dialog / modal radius. Default: 12px */
  radiusModal?: string;
  /** Pill / tag radius. Default: 999px */
  radiusPill?: string;
  /** Backdrop blur for `.ap-glass` surfaces (e.g. "12px" or "0px" for opaque). */
  glassBlur?: string;
}

export interface ThemeFonts {
  ui?: string;
  serif?: string;
  mono?: string;
  /** Optional Google Fonts CSS URL (https://fonts.googleapis.com/...) loaded on demand */
  googleFontsUrl?: string;
}

export interface ThemeIdentity {
  /** Wordmark shown in the sidebar header (e.g. "APSIS", "MUSE", "LE CHAT", "APSIS WORK") */
  wordmark?: string;
  /** Subtle titlebar desk path when on Home (e.g. "apsis // orbital desk") */
  deskLabel?: string;
  /** Greeting headline on Home Desk (e.g. "Start a session") */
  homeGreeting?: string;
  /** Composer placeholder on Home Desk */
  composerPlaceholder?: string;
  /** Agent label shown on live studio/browser cursor badges */
  agentName?: string;
}

export interface ThemeExtensionManifest {
  schemaVersion: 1;
  id: string;
  name: string;
  author: string;
  version: string;
  description: string;
  /** Short 2–3 word aesthetic tag shown in the gallery */
  tagline?: string;
  /** Preferred color mode when first activating this theme (user can still toggle dark/light) */
  recommendedMode?: "dark" | "light";
  /** Preview swatch hexes [bg, surface, accent, secondaryAccent] for the gallery card */
  swatches: [string, string, string, string];
  builtin?: boolean;

  identity?: ThemeIdentity;
  fonts?: ThemeFonts;
  geometry?: ThemeGeometry;

  slots?: {
    backdrop?: ThemeBackdropKind;
    /** Used when backdrop === "gradient": a CSS background string */
    customBackdropCss?: string;
    logo?: ThemeLogoKind;
    mascot?: ThemeMascotKind;
    cursor?: ThemeCursorKind;
    composerRim?: ThemeComposerRimKind;
    headerAccent?: ThemeHeaderAccentKind;
  };

  tokens: {
    dark: ThemeTokenPalette;
    light: ThemeTokenPalette;
  };
}

export interface ThemeValidationResult {
  ok: boolean;
  manifest?: ThemeExtensionManifest;
  error?: string;
}

const VALID_BACKDROPS = new Set<ThemeBackdropKind>([
  "saturn-ascii",
  "meta-aurora",
  "mistral-sunset",
  "corporate-grid",
  "gradient",
  "none",
]);

const VALID_LOGOS = new Set<ThemeLogoKind>([
  "saturn",
  "meta-ring",
  "mistral-m",
  "corporate-mark",
]);

const VALID_MASCOTS = new Set<ThemeMascotKind>(["none", "mistral-cat", "raccoon-pet"]);

const VALID_CURSORS = new Set<ThemeCursorKind>([
  "default",
  "mistral-paw",
  "meta-orb",
  "corporate-arrow",
]);

const VALID_RIMS = new Set<ThemeComposerRimKind>([
  "prismatic",
  "meta-iridescent",
  "mistral-sunset",
  "clean",
]);

const VALID_HEADER_ACCENTS = new Set<ThemeHeaderAccentKind>([
  "none",
  "mistral-stripe",
  "meta-glow",
  "corporate-rule",
]);

/** Safe CSS value guard — rejects url(javascript:), expression(), semicolons, braces. */
function isSafeCssValue(val: unknown): val is string {
  if (typeof val !== "string") return false;
  const trimmed = val.trim();
  if (!trimmed || trimmed.length > 260) return false;
  if (/[;{}<>]/.test(trimmed)) return false;
  if (/javascript:|expression\(|@import|url\(/i.test(trimmed)) return false;
  return true;
}

function sanitizePalette(raw: unknown): ThemeTokenPalette {
  const out: ThemeTokenPalette = {};
  if (!raw || typeof raw !== "object") return out;
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (!/^[a-z0-9-]+$/.test(k)) continue;
    if (isSafeCssValue(v)) {
      (out as Record<string, string>)[k] = v.trim();
    }
  }
  return out;
}

export function slugifyThemeId(raw: string): string {
  const slug = raw
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);
  return slug || `custom-${Date.now().toString(36)}`;
}

/**
 * Picks the theme's recommended mode. An explicit mode wins only when that
 * mode's palette is populated: older validators saved light-only themes as
 * "dark", so a stored mode with an empty palette falls back to the other one.
 */
function resolveRecommendedMode(
  raw: unknown,
  dark: ThemeTokenPalette,
  light: ThemeTokenPalette,
): "light" | "dark" {
  const hasDark = Object.keys(dark).length > 0;
  const hasLight = Object.keys(light).length > 0;
  if (raw === "dark") return hasDark || !hasLight ? "dark" : "light";
  if (raw === "light") return hasLight || !hasDark ? "light" : "dark";
  return hasDark ? "dark" : "light";
}

/**
 * Validates and sanitizes an untrusted JSON object into a safe
 * `ThemeExtensionManifest`. Rejects unsafe CSS payloads or malformed shapes.
 */
export function validateThemeManifest(input: unknown): ThemeValidationResult {
  if (!input || typeof input !== "object") {
    return { ok: false, error: "Theme file must be a JSON object." };
  }
  const obj = input as Record<string, unknown>;

  const name = typeof obj.name === "string" ? obj.name.trim() : "";
  if (!name) {
    return { ok: false, error: "Theme manifest is missing a valid 'name'." };
  }

  const rawId = typeof obj.id === "string" && obj.id.trim() ? obj.id.trim() : name;
  const id = slugifyThemeId(rawId);

  const tokensObj = obj.tokens as Record<string, unknown> | undefined;
  if (!tokensObj || typeof tokensObj !== "object") {
    return { ok: false, error: "Theme manifest must include a 'tokens' object with 'dark' and/or 'light' palettes." };
  }

  const dark = sanitizePalette(tokensObj.dark);
  const light = sanitizePalette(tokensObj.light);
  if (Object.keys(dark).length === 0 && Object.keys(light).length === 0) {
    return { ok: false, error: "Theme 'tokens' must define at least one valid CSS token in 'dark' or 'light'." };
  }

  const rawSwatches = Array.isArray(obj.swatches) ? obj.swatches : [];
  const swatches: [string, string, string, string] = [
    isSafeCssValue(rawSwatches[0]) ? rawSwatches[0] : (dark.bg ?? light.bg ?? "#0d1020"),
    isSafeCssValue(rawSwatches[1]) ? rawSwatches[1] : (dark["surface-solid"] ?? light["surface-solid"] ?? "#181d33"),
    isSafeCssValue(rawSwatches[2]) ? rawSwatches[2] : (dark.accent ?? light.accent ?? "#64b8ff"),
    isSafeCssValue(rawSwatches[3]) ? rawSwatches[3] : (dark.presence ?? light.presence ?? "#b982f6"),
  ];

  const rawSlots = (obj.slots && typeof obj.slots === "object"
    ? obj.slots
    : {}) as Record<string, unknown>;
  const backdrop = VALID_BACKDROPS.has(rawSlots.backdrop as ThemeBackdropKind)
    ? (rawSlots.backdrop as ThemeBackdropKind)
    : "none";
  const logo = VALID_LOGOS.has(rawSlots.logo as ThemeLogoKind)
    ? (rawSlots.logo as ThemeLogoKind)
    : "saturn";
  const mascot = VALID_MASCOTS.has(rawSlots.mascot as ThemeMascotKind)
    ? (rawSlots.mascot as ThemeMascotKind)
    : "none";
  const cursor = VALID_CURSORS.has(rawSlots.cursor as ThemeCursorKind)
    ? (rawSlots.cursor as ThemeCursorKind)
    : "default";
  const composerRim = VALID_RIMS.has(rawSlots.composerRim as ThemeComposerRimKind)
    ? (rawSlots.composerRim as ThemeComposerRimKind)
    : "clean";
  const headerAccent = VALID_HEADER_ACCENTS.has(rawSlots.headerAccent as ThemeHeaderAccentKind)
    ? (rawSlots.headerAccent as ThemeHeaderAccentKind)
    : "none";

  const rawFonts = (obj.fonts && typeof obj.fonts === "object"
    ? obj.fonts
    : {}) as Record<string, unknown>;
  const googleFontsUrl =
    typeof rawFonts.googleFontsUrl === "string" &&
    /^https:\/\/fonts\.googleapis\.com\/css2\?/i.test(rawFonts.googleFontsUrl.trim())
      ? rawFonts.googleFontsUrl.trim()
      : undefined;

  const rawGeom = (obj.geometry && typeof obj.geometry === "object"
    ? obj.geometry
    : {}) as Record<string, unknown>;

  const rawIdentity = (obj.identity && typeof obj.identity === "object"
    ? obj.identity
    : {}) as Record<string, unknown>;

  const manifest: ThemeExtensionManifest = {
    schemaVersion: 1,
    id,
    name: name.slice(0, 60),
    author: typeof obj.author === "string" && obj.author.trim() ? obj.author.trim().slice(0, 60) : "Community",
    version: typeof obj.version === "string" && obj.version.trim() ? obj.version.trim().slice(0, 20) : "1.0.0",
    description:
      typeof obj.description === "string" && obj.description.trim()
        ? obj.description.trim().slice(0, 240)
        : "Custom Apsis theme extension.",
    tagline:
      typeof obj.tagline === "string" && obj.tagline.trim()
        ? obj.tagline.trim().slice(0, 48)
        : undefined,
    recommendedMode: resolveRecommendedMode(obj.recommendedMode, dark, light),
    swatches,
    builtin: false,
    identity: {
      wordmark:
        typeof rawIdentity.wordmark === "string" && rawIdentity.wordmark.trim()
          ? rawIdentity.wordmark.trim().slice(0, 24)
          : undefined,
      deskLabel:
        typeof rawIdentity.deskLabel === "string" && rawIdentity.deskLabel.trim()
          ? rawIdentity.deskLabel.trim().slice(0, 48)
          : undefined,
      homeGreeting:
        typeof rawIdentity.homeGreeting === "string" && rawIdentity.homeGreeting.trim()
          ? rawIdentity.homeGreeting.trim().slice(0, 64)
          : undefined,
      composerPlaceholder:
        typeof rawIdentity.composerPlaceholder === "string" && rawIdentity.composerPlaceholder.trim()
          ? rawIdentity.composerPlaceholder.trim().slice(0, 120)
          : undefined,
      agentName:
        typeof rawIdentity.agentName === "string" && rawIdentity.agentName.trim()
          ? rawIdentity.agentName.trim().slice(0, 24)
          : undefined,
    },
    fonts: {
      ui: isSafeCssValue(rawFonts.ui) ? rawFonts.ui.trim() : undefined,
      serif: isSafeCssValue(rawFonts.serif) ? rawFonts.serif.trim() : undefined,
      mono: isSafeCssValue(rawFonts.mono) ? rawFonts.mono.trim() : undefined,
      googleFontsUrl,
    },
    geometry: {
      radiusControl: isSafeCssValue(rawGeom.radiusControl) ? rawGeom.radiusControl.trim() : undefined,
      radiusCard: isSafeCssValue(rawGeom.radiusCard) ? rawGeom.radiusCard.trim() : undefined,
      radiusModal: isSafeCssValue(rawGeom.radiusModal) ? rawGeom.radiusModal.trim() : undefined,
      radiusPill: isSafeCssValue(rawGeom.radiusPill) ? rawGeom.radiusPill.trim() : undefined,
      glassBlur: isSafeCssValue(rawGeom.glassBlur) ? rawGeom.glassBlur.trim() : undefined,
    },
    slots: {
      backdrop,
      customBackdropCss:
        backdrop === "gradient" && isSafeCssValue(rawSlots.customBackdropCss)
          ? rawSlots.customBackdropCss.trim()
          : undefined,
      logo,
      mascot,
      cursor,
      composerRim,
      headerAccent,
    },
    tokens: {
      dark,
      light,
    },
  };

  return { ok: true, manifest };
}
