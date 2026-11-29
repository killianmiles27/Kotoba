import { useKotobaStore } from "../lib/store";
import { resolveThemeManifest } from "./themeEngine";

export function useActiveTheme() {
  return useKotobaStore((state) => resolveThemeManifest(state.theme, state.customThemes));
}
