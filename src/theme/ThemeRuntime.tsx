import { useEffect, useLayoutEffect } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useKotobaStore } from "../lib/store";
import { applyThemeExtension } from "./themeEngine";
import { useActiveTheme } from "./useActiveTheme";

export function ThemeRuntime() {
  const theme = useActiveTheme();
  const mode = useKotobaStore((state) => state.colorMode);

  useLayoutEffect(() => {
    applyThemeExtension(theme, mode);
  }, [theme, mode]);

  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window) || window.__TAURI_INTERNALS__ === undefined) return;
    try {
      void getCurrentWindow().setTheme(mode).catch(() => {});
    } catch {
      // The web preview can expose mock IPC without a native window.
    }
  }, [mode]);

  return null;
}
