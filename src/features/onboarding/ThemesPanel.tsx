import React, { useRef, useState } from "react";
import { AlertTriangle, Check, Download, Moon, RotateCcw, Sun, Trash2, Upload } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { ACETATE_BINDER_THEME } from "../../theme/builtinThemes";
import { downloadThemeManifest } from "../../theme/themeEngine";
import { validateThemeManifest, type ThemeExtensionManifest } from "../../theme/themeSchema";

const MODES = [
  {
    id: "light" as const,
    label: "Light",
    name: "Daylight Milk-Acetate",
    note: "Crisp white work sheets on a frosted milk-acetate rail.",
  },
  {
    id: "dark" as const,
    label: "Dark",
    name: "Night Slate Binder",
    note: "Deep midnight enamel with calm, high-contrast ink.",
  },
];

const card: React.CSSProperties = {
  backgroundColor: "var(--bg-elevated)",
  border: "1px solid var(--border)",
};
const quiet: React.CSSProperties = { color: "var(--muted)" };

/**
 * Appearance panel: one Light / Dark decision between the two calibrated
 * binder surfaces (Daylight Milk-Acetate and Night Slate Binder), a live
 * typography specimen, and a plain JSON import for custom theme extensions.
 *
 * Deliberately small: no skin gallery, no mascot / backdrop / cursor pickers
 * and no theme builder. Custom themes arrive as validated manifests and can
 * be removed again at any time.
 */
export const ThemesPanel = React.memo(function ThemesPanel() {
  const colorMode = useKotobaStore((s) => s.colorMode);
  const setColorMode = useKotobaStore((s) => s.setColorMode);
  const theme = useKotobaStore((s) => s.theme);
  const setThemeAndMode = useKotobaStore((s) => s.setThemeAndMode);
  const customThemes = useKotobaStore((s) => s.customThemes);
  const installCustomTheme = useKotobaStore((s) => s.installCustomTheme);
  const removeCustomTheme = useKotobaStore((s) => s.removeCustomTheme);

  const [importJson, setImportJson] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const installFromRawJson = async (raw: string): Promise<void> => {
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
    const manifest: ThemeExtensionManifest = result.manifest;
    if (manifest.id === ACETATE_BINDER_THEME.id) manifest.id = `${manifest.id}-custom`;
    try {
      await installCustomTheme(manifest);
      await setThemeAndMode(manifest.id, manifest.recommendedMode ?? colorMode);
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : "Could not install this theme.");
      return;
    }
    setImportJson("");
    setStatusMsg(`Installed and applied “${manifest.name}”.`);
  };

  const handleFileImport = async (file: File | null): Promise<void> => {
    if (!file) return;
    try {
      await installFromRawJson(await file.text());
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : "Could not read theme file.");
    }
  };

  const handleReset = async (): Promise<void> => {
    setErrorMsg(null);
    setStatusMsg(null);
    try {
      for (const custom of customThemes) await removeCustomTheme(custom.id);
      await setThemeAndMode(ACETATE_BINDER_THEME.id, "light");
      setStatusMsg("Reset to Acetate Binder — Daylight Milk-Acetate.");
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : "Could not reset the theme.");
    }
  };

  return (
    <div
      data-testid="settings-panel-themes"
      className="flex min-h-0 flex-1 flex-col gap-[14px] overflow-y-auto p-[18px]"
    >
      <div>
        <div className="flex items-baseline gap-[8px]">
          <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>
            Appearance
          </div>
          <span
            className="font-mono-code text-[10px] leading-[14px] tracking-[0.14em] uppercase"
            style={quiet}
          >
            acetate binder
          </span>
        </div>
        <div className="mt-[2px] text-[11.5px] leading-[16px]" style={quiet}>
          Two calibrated surfaces. Every panel, tab, and keycap stays the same.
        </div>
      </div>

      {/* Light / Dark switcher */}
      <div className="grid grid-cols-1 gap-[10px] sm:grid-cols-2" role="group" aria-label="Appearance mode">
        {MODES.map((mode) => {
          const active = colorMode === mode.id;
          const Icon = mode.id === "light" ? Sun : Moon;
          const swatch = ACETATE_BINDER_THEME.tokens[mode.id];
          return (
            <button
              key={mode.id}
              type="button"
              aria-pressed={active}
              data-testid={`appearance-mode-${mode.id}`}
              onClick={() => void setColorMode(mode.id)}
              className="kt-transition flex flex-col gap-[8px] rounded-[var(--radius-card)] p-[12px] text-left hover:border-[var(--border-strong)]"
              style={{
                ...card,
                border: active ? "1px solid var(--accent)" : "1px solid var(--border)",
              }}
            >
              <span className="flex items-center justify-between gap-[8px]">
                <span
                  className="flex items-center gap-[7px] text-[13px] leading-[18px] font-semibold"
                  style={{ color: "var(--ink)" }}
                >
                  <Icon className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
                  {mode.label} · {mode.name}
                </span>
                {active && (
                  <span
                    className="font-mono-code inline-flex shrink-0 items-center gap-[3px] rounded-[3px] px-[6px] py-[1px] text-[9.5px] font-semibold uppercase"
                    style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                  >
                    <Check className="h-[10px] w-[10px]" strokeWidth={2.5} aria-hidden="true" />
                    Active
                  </span>
                )}
              </span>
              <span
                aria-hidden="true"
                className="flex h-[34px] items-center gap-[8px] rounded-[var(--radius-control)] px-[10px]"
                style={{ backgroundColor: swatch.bg, border: "1px solid var(--border)" }}
              >
                <span
                  className="flex h-[16px] w-[16px] items-center justify-center text-[9px] font-semibold"
                  style={{
                    backgroundColor: swatch.ink,
                    color: swatch.bg,
                    borderRadius: "3px",
                    fontFamily: "var(--font-serif)",
                  }}
                >
                  Aa
                </span>
                <span className="h-[3px] w-[70%] rounded-full" style={{ backgroundColor: swatch["ink-secondary"] }} />
              </span>
              <span className="text-[11.5px] leading-[16px]" style={quiet}>
                {mode.note}
              </span>
            </button>
          );
        })}
      </div>

      {/* Typography specimen */}
      <div
        data-testid="appearance-typography-preview"
        className="rounded-[var(--radius-card)] p-[14px]"
        style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)" }}
      >
        <div
          className="font-mono-code text-[10px] leading-[14px] tracking-[0.14em] uppercase"
          style={quiet}
        >
          Typography
        </div>
        <p
          className="mt-[8px] text-[19px] leading-[26px] tracking-[-0.015em]"
          style={{ fontFamily: "var(--font-serif)", color: "var(--ink)" }}
        >
          Quiet pages, sharp evidence.
        </p>
        <p
          className="mt-[4px] text-[12.5px] leading-[18px]"
          style={{ fontFamily: "var(--font-ui)", color: "var(--ink-secondary)" }}
        >
          Interface text set in the UI face — the same face used across every panel.
        </p>
        <p className="font-mono-code mt-[6px] text-[11px] leading-[16px]" style={quiet}>
          sha256: 89dd3728…301596 · monospace for hashes, paths and code
        </p>
      </div>

      {/* Custom theme JSON import */}
      <div
        data-testid="themes-subview-import"
        className="flex flex-col gap-[8px] rounded-[var(--radius-card)] p-[14px]"
        style={card}
      >
        <div className="flex flex-wrap items-center justify-between gap-[8px]">
          <label
            htmlFor="theme-import-json"
            className="text-[12px] font-medium"
            style={{ color: "var(--ink)" }}
          >
            Custom theme (JSON)
          </label>
          <div className="flex items-center gap-[6px]">
            <input
              ref={fileInputRef}
              type="file"
              accept=".kotoba-theme.json,.json,application/json"
              className="hidden"
              data-testid="theme-import-file"
              onChange={(e) => {
                void handleFileImport(e.target.files?.[0] ?? null);
                e.target.value = "";
              }}
            />
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[9px] text-[11.5px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Upload className="h-[12px] w-[12px]" strokeWidth={1.8} aria-hidden="true" /> Choose file
            </button>
            <button
              type="button"
              onClick={() => void handleReset()}
              data-testid="theme-reset-default"
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[9px] text-[11.5px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <RotateCcw className="h-[12px] w-[12px]" strokeWidth={1.8} aria-hidden="true" /> Reset to
              default
            </button>
          </div>
        </div>
        <textarea
          id="theme-import-json"
          data-testid="theme-import-json"
          rows={4}
          value={importJson}
          onChange={(e) => setImportJson(e.target.value)}
          placeholder='{ "schemaVersion": 1, "id": "my-skin", "name": "My Skin", "tokens": { … } }'
          className="font-mono-code w-full resize-none rounded-[var(--radius-control)] p-[8px] text-[11.5px] leading-[17px]"
          style={{
            backgroundColor: "var(--code-bg)",
            border: "1px solid var(--border-strong)",
            color: "var(--ink)",
          }}
        />
        <div className="flex items-center justify-between gap-[8px]">
          <span className="text-[11px] leading-[15px]" style={quiet}>
            Manifests are validated before install; unsafe CSS values are rejected.
          </span>
          <button
            type="button"
            disabled={!importJson.trim()}
            onClick={() => void installFromRawJson(importJson)}
            data-testid="theme-import-submit"
            className="kt-btn-primary h-[30px] shrink-0 px-[12px] text-[12px] disabled:opacity-50"
          >
            Validate &amp; Install
          </button>
        </div>
      </div>

      {errorMsg && (
        <div
          role="alert"
          className="flex items-start gap-[7px] rounded-[var(--radius-control)] px-[10px] py-[7px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
            color: "var(--danger)",
          }}
        >
          <AlertTriangle className="mt-[2px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
          <span className="min-w-0 flex-1">{errorMsg}</span>
        </div>
      )}
      {statusMsg && !errorMsg && (
        <div
          role="status"
          className="flex items-start gap-[7px] rounded-[var(--radius-control)] px-[10px] py-[7px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--accent-soft)",
            border: "1px solid var(--border-strong)",
            color: "var(--ink)",
          }}
        >
          <Check
            className="mt-[2px] h-[12px] w-[12px] shrink-0"
            strokeWidth={2.4}
            style={{ color: "var(--presence-mint)" }}
            aria-hidden="true"
          />
          <span className="min-w-0 flex-1">{statusMsg}</span>
        </div>
      )}

      {/* Installed custom themes */}
      {customThemes.length > 0 && (
        <div className="flex flex-col gap-[6px]" data-testid="custom-theme-list">
          {customThemes.map((custom) => (
            <div
              key={custom.id}
              data-testid={`theme-card-${custom.id}`}
              className="flex items-center justify-between gap-[8px] rounded-[var(--radius-control)] px-[10px] py-[7px]"
              style={{ border: "1px solid var(--border)" }}
            >
              <span
                className="min-w-0 truncate text-[12.5px] leading-[18px]"
                style={{ color: "var(--ink)" }}
              >
                {custom.name}
                <span className="font-mono-code ml-[6px] text-[10.5px]" style={quiet}>
                  v{custom.version} · {custom.author}
                </span>
              </span>
              <span className="flex shrink-0 items-center gap-[4px]">
                <button
                  type="button"
                  onClick={() => void setThemeAndMode(custom.id, custom.recommendedMode ?? colorMode)}
                  data-testid={`theme-apply-${custom.id}`}
                  className={
                    theme === custom.id
                      ? "kt-btn-secondary h-[26px] px-[9px] text-[11.5px] font-medium"
                      : "kt-btn-primary h-[26px] px-[10px] text-[11.5px] font-semibold"
                  }
                >
                  {theme === custom.id ? "Applied" : "Apply"}
                </button>
                <button
                  type="button"
                  onClick={() => downloadThemeManifest(custom)}
                  aria-label={`Download ${custom.name}`}
                  title="Download theme file"
                  data-testid={`theme-export-${custom.id}`}
                  className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center"
                >
                  <Download className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  onClick={() => void removeCustomTheme(custom.id)}
                  aria-label={`Remove ${custom.name}`}
                  title="Remove custom theme"
                  data-testid={`theme-remove-${custom.id}`}
                  className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center hover:text-[var(--danger)]"
                >
                  <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                </button>
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
});
