import React, { useCallback, useMemo, useRef, useState } from "react";
import {
  Palette,
  Check,
  Download,
  Upload,
  Plus,
  Trash2,
  Link2,
  Sparkles,
  Copy,
} from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { BUILTIN_THEMES, APSIS_DEFAULT_THEME } from "../../theme/builtinThemes";
import { downloadThemeManifest, getThemePalette } from "../../theme/themeEngine";
import { useActiveTheme } from "../../theme/useActiveTheme";
import {
  slugifyThemeId,
  validateThemeManifest,
  type ThemeBackdropKind,
  type ThemeComposerRimKind,
  type ThemeCursorKind,
  type ThemeExtensionManifest,
  type ThemeLogoKind,
  type ThemeMascotKind,
} from "../../theme/themeSchema";
import { KotobaLogo } from "../../theme/KotobaLogo";

type PanelSubView = "gallery" | "import" | "create";

interface BuilderDraft {
  name: string;
  author: string;
  description: string;
  wordmark: string;
  homeGreeting: string;
  recommendedMode: "dark" | "light";
  bg: string;
  railBg: string;
  surface: string;
  ink: string;
  accent: string;
  presence: string;
  radiusPreset: "sharp" | "balanced" | "soft";
  backdrop: ThemeBackdropKind;
  logo: ThemeLogoKind;
  mascot: ThemeMascotKind;
  cursor: ThemeCursorKind;
  composerRim: ThemeComposerRimKind;
}

function draftFromManifest(m: ThemeExtensionManifest): BuilderDraft {
  const mode = m.recommendedMode ?? "dark";
  const pal = getThemePalette(m, mode);
  const cardR = parseInt(m.geometry?.radiusCard ?? "12", 10);
  const radiusPreset = cardR <= 5 ? "sharp" : cardR >= 15 ? "soft" : "balanced";
  return {
    name: m.builtin ? `${m.name} Remix` : m.name,
    author: m.builtin ? "You" : m.author,
    description: m.description,
    wordmark: m.identity?.wordmark ?? "KOTOBA",
    homeGreeting: m.identity?.homeGreeting ?? "Start a session",
    recommendedMode: mode,
    bg: pal.bg ?? m.swatches[0] ?? "#0D1020",
    railBg: pal["rail-bg"] ?? m.swatches[0] ?? "#080912",
    surface: pal["surface-solid"] ?? m.swatches[1] ?? "#14192E",
    ink: pal.ink ?? (mode === "light" ? "#161B26" : "#EDF2FF"),
    accent: pal["accent-btn"] ?? m.swatches[2] ?? "#4F86F7",
    presence: pal.presence ?? m.swatches[3] ?? "#B982F6",
    radiusPreset,
    backdrop: m.slots?.backdrop ?? "none",
    logo: m.slots?.logo ?? "saturn",
    mascot: m.slots?.mascot ?? "none",
    cursor: m.slots?.cursor ?? "default",
    composerRim: m.slots?.composerRim ?? "clean",
  };
}

function buildManifestFromDraft(d: BuilderDraft): ThemeExtensionManifest {
  const isLight = d.recommendedMode === "light";
  const radiusMap = {
    sharp: { control: "3px", card: "4px", modal: "4px", pill: "3px", blur: "0px" },
    balanced: { control: "6px", card: "10px", modal: "12px", pill: "999px", blur: "8px" },
    soft: { control: "10px", card: "18px", modal: "18px", pill: "999px", blur: "16px" },
  }[d.radiusPreset];

  const palette = {
    "rail-bg": d.railBg,
    "rail-surface": d.surface,
    "rail-hover": isLight ? "rgba(0,0,0,0.06)" : "rgba(255,255,255,0.07)",
    "rail-active": isLight ? "rgba(0,0,0,0.1)" : "rgba(255,255,255,0.12)",
    "rail-border": isLight ? "rgba(0,0,0,0.1)" : "rgba(255,255,255,0.1)",
    "rail-ink": d.ink,
    "rail-ink-secondary": isLight ? "#4B5563" : "#B4C0D4",
    "rail-muted": isLight ? "#6B7280" : "#7F8EA6",
    "rail-accent": d.accent,
    bg: d.bg,
    "bg-rail": d.railBg,
    "bg-elevated": d.surface,
    surface: d.surface,
    "surface-solid": d.surface,
    "surface-2": isLight ? "rgba(0,0,0,0.04)" : "rgba(255,255,255,0.06)",
    "surface-hover": isLight ? "rgba(0,0,0,0.07)" : "rgba(255,255,255,0.1)",
    "accent-soft": `color-mix(in srgb, ${d.accent} ${isLight ? 13 : 18}%, transparent)`,
    border: isLight ? "rgba(0,0,0,0.12)" : "rgba(255,255,255,0.12)",
    "border-strong": isLight ? "rgba(0,0,0,0.24)" : "rgba(255,255,255,0.24)",
    ink: d.ink,
    "ink-secondary": isLight ? "#374151" : "#B8C4D8",
    muted: isLight ? "#64748B" : "#8090AA",
    accent: d.accent,
    "accent-hover": d.accent,
    "accent-btn": d.accent,
    "accent-btn-hover": d.accent,
    "accent-btn-active": d.accent,
    "accent-btn-ink": "#FFFFFF",
    "focus-ring": d.accent,
    presence: d.presence,
    "presence-cyan": d.accent,
    "presence-ink": isLight ? "#FFFFFF" : "#0B0F14",
    "composer-tools": d.railBg,
    "doc-stage": d.bg,
    "chat-scrim": "none",
  };

  return {
    schemaVersion: 1,
    id: slugifyThemeId(d.name),
    name: d.name.trim() || "Custom Theme",
    author: d.author.trim() || "You",
    version: "1.0.0",
    tagline: "Custom Extension",
    description: d.description.trim() || "User-crafted Kotoba theme extension.",
    recommendedMode: d.recommendedMode,
    swatches: [d.bg, d.surface, d.accent, d.presence],
    builtin: false,
    identity: {
      wordmark: d.wordmark.trim() || "KOTOBA",
      deskLabel: `${(d.wordmark.trim() || "kotoba").toLowerCase()} // workspace`,
      homeGreeting: d.homeGreeting.trim() || "Start a session",
      agentName: d.wordmark.trim() || "Kotoba",
    },
    geometry: {
      radiusControl: radiusMap.control,
      radiusCard: radiusMap.card,
      radiusModal: radiusMap.modal,
      radiusPill: radiusMap.pill,
      glassBlur: radiusMap.blur,
    },
    slots: {
      backdrop: d.backdrop,
      logo: d.logo,
      mascot: d.mascot,
      cursor: d.cursor,
      composerRim: d.composerRim,
      headerAccent: d.mascot === "mistral-cat" ? "mistral-stripe" : "none",
    },
    tokens: {
      dark: palette,
      light: palette,
    },
  };
}

interface ThemeCardProps {
  theme: ThemeExtensionManifest;
  isActive: boolean;
  onActivate: (theme: ThemeExtensionManifest) => void;
  onRemix: (theme: ThemeExtensionManifest) => void;
  onRemove: (id: string) => void;
}

/**
 * One gallery skin card. Memoized: with stable parent callbacks it only
 * re-renders when its own theme/active state changes, so opening or
 * interacting with the Themes tab never repaints every preview. Preview
 * washes are a single flat gradient each (no layered shadows/filters).
 */
const ThemeCard = React.memo(function ThemeCard({
  theme: t,
  isActive,
  onActivate,
  onRemix,
  onRemove,
}: ThemeCardProps) {
  const [cBg, cSurface, cAccent, cSecondary] = t.swatches;
  const accentTint = (percent: number) => `color-mix(in srgb, ${cAccent} ${percent}%, transparent)`;
  const isMistralPreview = t.id === "mistral" || t.slots?.mascot === "mistral-cat";
  const isCorporatePreview =
    t.id === "corporate" || t.slots?.backdrop === "corporate-grid";
  const backdropWash: React.CSSProperties =
    t.slots?.backdrop === "meta-aurora"
      ? { background: `radial-gradient(130px 64px at 74% 20%, ${accentTint(18)}, transparent 70%)` }
      : t.slots?.backdrop === "corporate-grid"
        ? {
            backgroundImage: `linear-gradient(${accentTint(9)} 1px, transparent 1px)`,
            backgroundSize: "12px 12px",
          }
        : t.slots?.backdrop === "mistral-sunset"
          ? { background: `linear-gradient(180deg, transparent 55%, ${accentTint(16)} 100%)` }
          : t.slots?.backdrop === "saturn-ascii"
            ? { background: `radial-gradient(120px 60px at 70% 28%, ${accentTint(14)}, transparent 70%)` }
            : {};
  return (
    <div
      data-testid={`theme-card-${t.id}`}
      data-active={isActive ? "true" : undefined}
      className="kt-transition flex flex-col overflow-hidden rounded-[8px]"
      style={{
        backgroundColor: "var(--bg-elevated)",
        border: isActive ? "1.5px solid var(--accent)" : "1px solid var(--border)",
      }}
    >
      {/* Mini live visual skin preview */}
      <div className="relative flex h-[60px] w-full overflow-hidden p-[8px]" style={{ backgroundColor: cBg }}>
        <div aria-hidden="true" className="pointer-events-none absolute inset-0" style={backdropWash} />
        {t.slots?.headerAccent === "mistral-stripe" && (
          <div className="mistral-sunset-stripe absolute inset-x-0 top-0" />
        )}
        {t.slots?.headerAccent === "meta-glow" && (
          <div
            aria-hidden="true"
            className="absolute inset-x-0 top-0 h-[3px]"
            style={{ background: "linear-gradient(90deg, #0064E0 0%, #8B5CF6 55%, #22D3EE 100%)" }}
          />
        )}
        {t.slots?.headerAccent === "corporate-rule" && (
          <div aria-hidden="true" className="absolute inset-x-0 top-0 h-[2px]" style={{ backgroundColor: cAccent }} />
        )}
        {/* Mini rail */}
        <div
          className="relative z-[1] flex w-[42px] shrink-0 flex-col justify-between rounded-[4px] p-[5px]"
          style={{
            backgroundColor: cSurface,
            border: isCorporatePreview ? "1px solid rgba(17,24,39,0.16)" : "1px solid rgba(128,128,128,0.22)",
          }}
        >
          <KotobaLogo size={14} logoOverride={t.slots?.logo ?? "saturn"} />
          <div className="flex flex-col gap-[3px]">
            <span className="h-[3px] w-full rounded-full opacity-45" style={{ backgroundColor: cAccent }} />
            <span className="h-[3px] w-[70%] rounded-full opacity-25" style={{ backgroundColor: cSecondary }} />
          </div>
        </div>
        {/* Mini workspace + composer */}
        <div className="relative z-[1] ml-[8px] flex min-w-0 flex-1 flex-col justify-between">
          <div className="flex items-start justify-between gap-[6px]">
            <div className="min-w-0">
              <span
                className="font-mono-code block truncate text-[9px] font-semibold tracking-[0.12em] uppercase"
                style={{ color: cAccent }}
              >
                {t.identity?.wordmark ?? t.name}
              </span>
              {t.identity?.homeGreeting && (
                <span className="block truncate text-[7.5px] leading-[10px]" style={{ color: cSecondary, opacity: 0.85 }}>
                  {t.identity.homeGreeting}
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-[3px]">
              {t.swatches.map((hex, idx) => (
                <span
                  key={idx}
                  className="h-[8px] w-[8px] rounded-full"
                  style={{ backgroundColor: hex, border: "1px solid rgba(128,128,128,0.35)" }}
                />
              ))}
            </div>
          </div>
          <div
            className="relative flex h-[26px] items-center justify-between px-[7px]"
            style={{
              backgroundColor: cSurface,
              borderRadius: t.geometry?.radiusCard ?? "8px",
              border: `1px solid ${accentTint(isCorporatePreview ? 40 : 33)}`,
            }}
          >
            <span className="h-[4px] w-[58%] rounded-full opacity-35" style={{ backgroundColor: cSecondary }} />
            <span
              className="h-[14px] w-[14px] shrink-0"
              style={{
                backgroundColor: cAccent,
                borderRadius:
                  t.id === "muse" || t.slots?.backdrop === "meta-aurora"
                    ? "999px"
                    : (t.geometry?.radiusControl ?? "4px"),
              }}
            />
            {/* Chonk cat perches on the composer rim. Anchored to the bar itself
                (bottom-full) and inset left of the 4 swatch dots, so it never
                touches them at any card width. */}
            {isMistralPreview && (
              <svg
                width="28"
                height="19"
                viewBox="0 0 28 19"
                shapeRendering="crispEdges"
                aria-hidden="true"
                className="pointer-events-none absolute right-[50px] bottom-full z-[2]"
              >
                <rect x="1" y="10" width="2" height="2" fill="#1F1D1A" />
                <rect x="0" y="12" width="2" height="3" fill="#1F1D1A" />
                <rect x="1" y="15" width="3" height="2" fill="#1F1D1A" />
                <rect x="6" y="8" width="16" height="10" fill="#1F1D1A" />
                <rect x="5" y="10" width="18" height="8" fill="#1F1D1A" />
                <rect x="4" y="13" width="20" height="5" fill="#1F1D1A" />
                <rect x="8" y="14" width="12" height="4" fill="#FFF3D1" />
                <rect x="10" y="13" width="8" height="2" fill="#FFD800" />
                <rect x="17" y="2" width="2" height="3" fill="#1F1D1A" />
                <rect x="25" y="2" width="2" height="3" fill="#1F1D1A" />
                <rect x="16" y="4" width="12" height="8" fill="#1F1D1A" />
                <rect x="15" y="6" width="14" height="5" fill="#1F1D1A" />
                <rect x="17" y="9" width="10" height="3" fill="#FFF3D1" />
                <rect x="19" y="7" width="2" height="2" fill="#FFD800" />
                <rect x="24" y="7" width="2" height="2" fill="#FFD800" />
                <rect x="21" y="10" width="2" height="1" fill="#FA500F" />
                <rect x="14" y="17" width="4" height="2" fill="#FFF3D1" />
                <rect x="21" y="17" width="4" height="2" fill="#FFF3D1" />
              </svg>
            )}
          </div>
        </div>
      </div>

      {/* Card body */}
      <div className="flex flex-1 flex-col justify-between gap-[6px] p-[9px]">
        <div>
          {t.tagline && (
            <div
              className="font-mono-code truncate text-[9px] leading-[12px] tracking-[0.16em] uppercase"
              style={{ color: "var(--accent)" }}
            >
              {t.tagline}
            </div>
          )}
          <div className="flex items-center justify-between gap-[6px]">
            <span className="truncate text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
              {t.name}
            </span>
            {isActive && (
              <span
                className="font-mono-code inline-flex shrink-0 items-center gap-[3px] rounded-[4px] px-[6px] py-[1px] text-[9.5px] font-semibold uppercase"
                style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
              >
                <Check className="h-[10px] w-[10px]" strokeWidth={2.5} />
                Active
              </span>
            )}
          </div>
          <p className="mt-[2px] line-clamp-2 text-[11px] leading-[15px]" style={{ color: "var(--muted)" }} title={t.description}>
            {t.description}
          </p>
          <div className="mt-[6px] flex flex-wrap items-center gap-[4px]">
            {t.slots?.mascot === "mistral-cat" && (
              <span
                className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px]"
                style={{ backgroundColor: "var(--surface-2)", color: "var(--ink-secondary)" }}
              >
                + chonk cat
              </span>
            )}
            {t.slots?.mascot === "raccoon-pet" && (
              <span
                className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px]"
                style={{ backgroundColor: "var(--surface-2)", color: "var(--ink-secondary)" }}
              >
                + pixel raccoon
              </span>
            )}
            {t.slots?.cursor === "mistral-paw" && (
              <span
                className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px]"
                style={{ backgroundColor: "var(--surface-2)", color: "var(--ink-secondary)" }}
              >
                + paw cursor
              </span>
            )}
            <span
              className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px]"
              style={{ backgroundColor: "var(--surface-2)", color: "var(--muted)" }}
            >
              {t.builtin ? "built-in" : `v${t.version} · ${t.author}`}
            </span>
          </div>
        </div>

        {/* Actions */}
        <div className="flex items-center justify-between gap-[6px] pt-[4px]" style={{ borderTop: "1px solid var(--border)" }}>
          <button
            type="button"
            onClick={() => void onActivate(t)}
            data-testid={`theme-apply-${t.id}`}
            className={isActive ? "kt-btn-secondary h-[26px] px-[9px] text-[11.5px] font-medium" : "kt-btn-primary h-[26px] px-[10px] text-[11.5px] font-semibold"}
          >
            {isActive ? "Applied" : "Apply skin"}
          </button>
          <div className="flex items-center gap-[2px]">
            <button
              type="button"
              onClick={() => onRemix(t)}
              title="Fork & customize this theme"
              aria-label={`Remix ${t.name}`}
              className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center"
            >
              <Copy className="h-[13px] w-[13px]" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              onClick={() => downloadThemeManifest(t)}
              title="Download theme file"
              aria-label={`Download ${t.name}`}
              data-testid={`theme-export-${t.id}`}
              className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center"
            >
              <Download className="h-[13px] w-[13px]" strokeWidth={1.75} />
            </button>
            {!t.builtin && (
              <button
                type="button"
                onClick={() => onRemove(t.id)}
                title="Remove custom theme"
                aria-label={`Remove ${t.name}`}
                className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center hover:text-[var(--danger)]"
              >
                <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
});

// Memoized: the settings shell re-renders on unrelated store slices, but
// this panel only needs to re-render on its own selectors / local state.
export const ThemesPanel = React.memo(function ThemesPanel() {
  const activeTheme = useActiveTheme();
  const activeThemeId = activeTheme.id;
  const customThemes = useKotobaStore((s) => s.customThemes);
  const setThemeAndMode = useKotobaStore((s) => s.setThemeAndMode);
  const installCustomTheme = useKotobaStore((s) => s.installCustomTheme);
  const removeCustomTheme = useKotobaStore((s) => s.removeCustomTheme);

  const [subView, setSubView] = useState<PanelSubView>("gallery");
  const [importJson, setImportJson] = useState("");
  const [importUrl, setImportUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const [draft, setDraft] = useState<BuilderDraft>(() =>
    draftFromManifest(activeTheme),
  );

  const allThemes = useMemo(
    () => [...BUILTIN_THEMES, ...customThemes],
    [customThemes],
  );

  // Stable callbacks so memoized ThemeCards never re-render on panel state changes.
  // Single synchronous store update (theme + mode in one patch), so a
  // dark->light switch pays one render + one style recalc, not two.
  const handleActivate = useCallback(
    async (manifest: ThemeExtensionManifest) => {
      setErrorMsg(null);
      await setThemeAndMode(manifest.id, manifest.recommendedMode);
      setStatusMsg(`Activated "${manifest.name}"`);
    },
    [setThemeAndMode],
  );
  const handleRemix = useCallback((manifest: ThemeExtensionManifest) => {
    setDraft(draftFromManifest(manifest));
    setSubView("create");
  }, []);
  const handleRemoveTheme = useCallback(
    (id: string) => {
      void removeCustomTheme(id);
    },
    [removeCustomTheme],
  );

  const installFromRawJson = async (raw: string) => {
    setErrorMsg(null);
    setStatusMsg(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      setErrorMsg("Invalid JSON syntax. Please check the theme file.");
      return;
    }
    const result = validateThemeManifest(parsed);
    if (!result.ok || !result.manifest) {
      setErrorMsg(result.error ?? "Theme manifest failed validation.");
      return;
    }
    if (BUILTIN_THEMES.some((b) => b.id === result.manifest!.id)) {
      result.manifest.id = `${result.manifest.id}-custom`;
    }
    await installCustomTheme(result.manifest);
    await handleActivate(result.manifest);
    setImportJson("");
    setSubView("gallery");
  };

  const handleFileImport = async (file: File | null) => {
    if (!file) return;
    try {
      const text = await file.text();
      await installFromRawJson(text);
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : "Could not read theme file.");
    }
  };

  const handleUrlImport = async () => {
    const trimmed = importUrl.trim();
    if (!trimmed) return;
    if (!/^https?:\/\//i.test(trimmed)) {
      setErrorMsg("Please enter a valid https:// URL pointing to a .json theme manifest.");
      return;
    }
    setBusy(true);
    setErrorMsg(null);
    try {
      const res = await fetch(trimmed);
      if (!res.ok) throw new Error(`HTTP ${res.status} while downloading theme.`);
      const text = await res.text();
      await installFromRawJson(text);
      setImportUrl("");
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : "Could not download theme from URL.");
    } finally {
      setBusy(false);
    }
  };

  const handleSaveCreatedTheme = async () => {
    const manifest = buildManifestFromDraft(draft);
    if (BUILTIN_THEMES.some((b) => b.id === manifest.id)) {
      manifest.id = `${manifest.id}-custom`;
    }
    await installCustomTheme(manifest);
    await handleActivate(manifest);
    setSubView("gallery");
  };

  return (
    <div
      data-testid="settings-panel-themes"
      className="flex min-h-0 flex-1 flex-col p-[18px]"
    >
      {/* Header + Subview Switcher */}
      <div className="mb-[12px] flex flex-wrap items-center justify-between gap-[10px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <Palette
              className="h-[14px] w-[14px] shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--accent)" }}
              aria-hidden="true"
            />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>
              Themes &amp; Skins
            </div>
            <span
              className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase"
              style={{ color: "var(--muted)" }}
            >
              {allThemes.length} INSTALLED
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Custom themes — switch, import, download, or craft your own.
          </div>
        </div>

        <div className="flex items-center gap-[4px]">
          <button
            type="button"
            onClick={() => setSubView("gallery")}
            aria-pressed={subView === "gallery"}
            data-testid="themes-subview-gallery"
            className="kt-transition h-[28px] rounded-[6px] px-[10px] text-[12px] font-medium"
            style={{
              backgroundColor: subView === "gallery" ? "var(--accent-soft)" : "transparent",
              color: subView === "gallery" ? "var(--ink)" : "var(--ink-secondary)",
              border: subView === "gallery" ? "1px solid var(--accent)" : "1px solid var(--border)",
            }}
          >
            Gallery
          </button>
          <button
            type="button"
            onClick={() => setSubView("import")}
            aria-pressed={subView === "import"}
            data-testid="themes-subview-import"
            className="kt-transition flex h-[28px] items-center gap-[5px] rounded-[6px] px-[10px] text-[12px] font-medium"
            style={{
              backgroundColor: subView === "import" ? "var(--accent-soft)" : "transparent",
              color: subView === "import" ? "var(--ink)" : "var(--ink-secondary)",
              border: subView === "import" ? "1px solid var(--accent)" : "1px solid var(--border)",
            }}
          >
            <Upload className="h-[12px] w-[12px]" strokeWidth={1.8} />
            <span>Import</span>
          </button>
          <button
            type="button"
            onClick={() => {
              setDraft(draftFromManifest(activeTheme));
              setSubView("create");
            }}
            aria-pressed={subView === "create"}
            data-testid="themes-subview-create"
            className="kt-transition flex h-[28px] items-center gap-[5px] rounded-[6px] px-[10px] text-[12px] font-medium"
            style={{
              backgroundColor: subView === "create" ? "var(--accent-soft)" : "transparent",
              color: subView === "create" ? "var(--ink)" : "var(--ink-secondary)",
              border: subView === "create" ? "1px solid var(--accent)" : "1px solid var(--border)",
            }}
          >
            <Plus className="h-[12px] w-[12px]" strokeWidth={2} />
            <span>Create</span>
          </button>
        </div>
      </div>

      {errorMsg && (
        <div
          role="alert"
          className="mb-[10px] rounded-[5px] px-[10px] py-[7px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            borderLeft: "2px solid var(--danger)",
          }}
        >
          {errorMsg}
        </div>
      )}

      {statusMsg && !errorMsg && (
        <div
          role="status"
          className="mb-[10px] flex items-center justify-between rounded-[5px] px-[10px] py-[6px] text-[12px] leading-[16px]"
          style={{
            backgroundColor: "var(--accent-soft)",
            color: "var(--ink)",
            border: "1px solid var(--border-strong)",
          }}
        >
          <span>{statusMsg}</span>
          <button
            type="button"
            onClick={() => setStatusMsg(null)}
            className="text-[11px] opacity-75 hover:opacity-100"
          >
            Dismiss
          </button>
        </div>
      )}

      {/* SUBVIEW 1: SKIN GALLERY */}
      {subView === "gallery" && (
        <div className="min-h-0 flex-1 overflow-y-auto pr-[2px]">
          <div className="grid grid-cols-1 gap-[10px] sm:grid-cols-2">
            {allThemes.map((t) => (
              <ThemeCard
                key={t.id}
                theme={t}
                isActive={t.id === activeThemeId}
                onActivate={handleActivate}
                onRemix={handleRemix}
                onRemove={handleRemoveTheme}
              />
            ))}
          </div>
        </div>
      )}

      {/* SUBVIEW 2: IMPORT / DOWNLOAD THEME */}
      {subView === "import" && (
        <div className="flex min-h-0 flex-1 flex-col gap-[12px] overflow-y-auto pr-[2px]">
          <input
            ref={fileInputRef}
            type="file"
            accept=".apsis-theme.json,.kotoba-theme.json,.json,application/json"
            className="hidden"
            onChange={(e) => {
              void handleFileImport(e.target.files?.[0] ?? null);
              e.target.value = "";
            }}
          />

          {/* File upload dropbox */}
          <div
            className="flex flex-col items-center justify-center gap-[8px] rounded-[8px] p-[18px] text-center"
            style={{
              backgroundColor: "var(--bg-elevated)",
              border: "1px dashed var(--border-strong)",
            }}
          >
            <Upload className="h-[18px] w-[18px]" style={{ color: "var(--accent)" }} />
            <div className="text-[12.5px] font-medium" style={{ color: "var(--ink)" }}>
              Install a custom theme file
            </div>
            <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              Accepts .kotoba-theme.json or plain .json — unsafe CSS is rejected before install.
            </div>
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              className="kt-btn-primary mt-[4px] h-[30px] px-[12px] text-[12px]"
            >
              Choose JSON file
            </button>
          </div>

          {/* Download from URL */}
          <div
            className="rounded-[8px] p-[12px]"
            style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
          >
            <label
              htmlFor="theme-import-url"
              className="mb-[6px] flex items-center gap-[6px] text-[12px] font-medium"
              style={{ color: "var(--ink)" }}
            >
              <Link2 className="h-[13px] w-[13px]" style={{ color: "var(--accent)" }} />
              Download theme from URL
            </label>
            <div className="flex gap-[8px]">
              <input
                id="theme-import-url"
                type="url"
                value={importUrl}
                onChange={(e) => setImportUrl(e.target.value)}
                placeholder="https://example.com/my-theme.kotoba-theme.json"
                className="kt-field min-w-0 flex-1 text-[12px]"
              />
              <button
                type="button"
                disabled={!importUrl.trim() || busy}
                onClick={() => void handleUrlImport()}
                className="kt-btn-primary h-[36px] shrink-0 px-[12px] text-[12px]"
              >
                {busy ? "Fetching…" : "Download & Install"}
              </button>
            </div>
          </div>

          {/* Paste JSON */}
          <div
            className="flex flex-1 flex-col rounded-[8px] p-[12px]"
            style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
          >
            <div className="mb-[6px] flex items-center justify-between">
              <label htmlFor="theme-import-json" className="text-[12px] font-medium" style={{ color: "var(--ink)" }}>
                Or paste theme manifest JSON
              </label>
              <button
                type="button"
                onClick={() =>
                  setImportJson(JSON.stringify({ ...APSIS_DEFAULT_THEME, id: "my-theme", name: "My Custom Skin", builtin: false }, null, 2))
                }
                className="kt-btn-secondary h-[24px] px-[8px] text-[11px]"
              >
                Load starter template
              </button>
            </div>
            <textarea
              id="theme-import-json"
              rows={6}
              value={importJson}
              onChange={(e) => setImportJson(e.target.value)}
              placeholder='{ "schemaVersion": 1, "id": "my-skin", "name": "My Skin", "tokens": { ... } }'
              className="font-mono-code w-full flex-1 resize-none rounded-[6px] p-[8px] text-[11.5px] leading-[17px]"
              style={{
                backgroundColor: "var(--code-bg)",
                border: "1px solid var(--border-strong)",
                color: "var(--ink)",
              }}
            />
            <div className="mt-[8px] flex justify-end">
              <button
                type="button"
                disabled={!importJson.trim()}
                onClick={() => void installFromRawJson(importJson)}
                className="kt-btn-primary h-[30px] px-[12px] text-[12px]"
              >
                Validate &amp; Install
              </button>
            </div>
          </div>
        </div>
      )}

      {/* SUBVIEW 3: CREATE / REMIX THEME STUDIO */}
      {subView === "create" && (
        <div className="flex min-h-0 flex-1 flex-col gap-[12px] overflow-y-auto pr-[2px]">
          <div className="grid grid-cols-1 gap-[10px] sm:grid-cols-2">
            <div>
              <label className="mb-[4px] block text-[11px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                Skin name
              </label>
              <input
                type="text"
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                className="kt-field w-full text-[12.5px]"
              />
            </div>
            <div>
              <label className="mb-[4px] block text-[11px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                Sidebar wordmark
              </label>
              <input
                type="text"
                value={draft.wordmark}
                onChange={(e) => setDraft({ ...draft, wordmark: e.target.value })}
                className="kt-field w-full text-[12.5px]"
              />
            </div>
            <div>
              <label className="mb-[4px] block text-[11px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                Home greeting
              </label>
              <input
                type="text"
                value={draft.homeGreeting}
                onChange={(e) => setDraft({ ...draft, homeGreeting: e.target.value })}
                className="kt-field w-full text-[12.5px]"
              />
            </div>
            <div>
              <label className="mb-[4px] block text-[11px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                Base mode
              </label>
              <select
                value={draft.recommendedMode}
                onChange={(e) =>
                  setDraft({ ...draft, recommendedMode: e.target.value as "dark" | "light" })
                }
                className="kt-field w-full text-[12.5px]"
              >
                <option value="dark">Dark</option>
                <option value="light">Light</option>
              </select>
            </div>
          </div>

          {/* Color pickers */}
          <div
            className="rounded-[8px] p-[12px]"
            style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
          >
            <div className="mb-[8px] text-[11.5px] font-semibold" style={{ color: "var(--ink)" }}>
              Core Palette
            </div>
            <div className="grid grid-cols-3 gap-[8px] sm:grid-cols-6">
              {(
                [
                  ["bg", "Canvas"],
                  ["railBg", "Sidebar"],
                  ["surface", "Surface"],
                  ["ink", "Ink"],
                  ["accent", "Accent"],
                  ["presence", "Presence"],
                ] as const
              ).map(([key, label]) => (
                <label key={key} className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                  <span>{label}</span>
                  <div className="flex items-center gap-[5px]">
                    <input
                      type="color"
                      value={draft[key].startsWith("#") ? draft[key] : "#4f86f7"}
                      onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
                      className="h-[26px] w-[32px] cursor-pointer rounded-[4px] border-0 bg-transparent p-0"
                    />
                    <span className="font-mono-code text-[10px]" style={{ color: "var(--ink-secondary)" }}>
                      {draft[key].slice(0, 7)}
                    </span>
                  </div>
                </label>
              ))}
            </div>
          </div>

          {/* Extension slots */}
          <div
            className="rounded-[8px] p-[12px]"
            style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
          >
            <div className="mb-[8px] flex items-center gap-[6px] text-[11.5px] font-semibold" style={{ color: "var(--ink)" }}>
              <Sparkles className="h-[13px] w-[13px]" style={{ color: "var(--accent)" }} />
              Visual Slots &amp; Geometry
            </div>
            <div className="grid grid-cols-2 gap-[8px] sm:grid-cols-3">
              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Backdrop</span>
                <select
                  value={draft.backdrop}
                  onChange={(e) => setDraft({ ...draft, backdrop: e.target.value as ThemeBackdropKind })}
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="saturn-ascii">Saturn ASCII</option>
                  <option value="meta-aurora">Meta Aurora</option>
                  <option value="mistral-sunset">Mistral Sunset</option>
                  <option value="corporate-grid">Corporate Grid</option>
                  <option value="none">Clean Solid</option>
                </select>
              </label>

              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Brand mark</span>
                <select
                  value={draft.logo}
                  onChange={(e) => setDraft({ ...draft, logo: e.target.value as ThemeLogoKind })}
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="saturn">Kotoba Saturn</option>
                  <option value="meta-ring">Meta Iridescent Ring</option>
                  <option value="mistral-m">Mistral Pixel M</option>
                  <option value="corporate-mark">Corporate Monogram</option>
                </select>
              </label>

              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Mascot</span>
                <select
                  value={draft.mascot}
                  onChange={(e) => setDraft({ ...draft, mascot: e.target.value as ThemeMascotKind })}
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="none">None</option>
                  <option value="mistral-cat">Mistral Chonk Cat</option>
                  <option value="raccoon-pet">Pixel Raccoon</option>
                </select>
              </label>

              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Agent cursor</span>
                <select
                  value={draft.cursor}
                  onChange={(e) => setDraft({ ...draft, cursor: e.target.value as ThemeCursorKind })}
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="default">Kotoba Pointer</option>
                  <option value="mistral-paw">Mistral Pixel Paw</option>
                  <option value="meta-orb">Meta Ring Reticle</option>
                  <option value="corporate-arrow">Executive Pointer</option>
                </select>
              </label>

              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Composer rim</span>
                <select
                  value={draft.composerRim}
                  onChange={(e) => setDraft({ ...draft, composerRim: e.target.value as ThemeComposerRimKind })}
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="prismatic">Kotoba Prismatic</option>
                  <option value="meta-iridescent">Meta Iridescent</option>
                  <option value="mistral-sunset">Mistral Sunset</option>
                  <option value="clean">Clean Focus Ring</option>
                </select>
              </label>

              <label className="flex flex-col gap-[4px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>Corner style</span>
                <select
                  value={draft.radiusPreset}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      radiusPreset: e.target.value as "sharp" | "balanced" | "soft",
                    })
                  }
                  className="kt-field h-[32px] text-[12px]"
                >
                  <option value="sharp">Sharp Editorial (3–4px)</option>
                  <option value="balanced">Balanced (6–10px)</option>
                  <option value="soft">Soft Fluid (10–18px)</option>
                </select>
              </label>
            </div>
          </div>

          <div className="flex items-center justify-end gap-[8px] pt-[4px]">
            <button
              type="button"
              onClick={() => downloadThemeManifest(buildManifestFromDraft(draft))}
              className="kt-btn-secondary flex h-[32px] items-center gap-[6px] px-[10px] text-[12px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[13px] w-[13px]" />
              <span>Export JSON</span>
            </button>
            <button
              type="button"
              onClick={() => void handleSaveCreatedTheme()}
              data-testid="theme-builder-save"
              className="kt-btn-primary h-[32px] px-[14px] text-[12px]"
            >
              Save &amp; Apply Skin
            </button>
          </div>
        </div>
      )}
    </div>
  );
});
