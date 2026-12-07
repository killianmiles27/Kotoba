/**
 * Shared IPC plumbing used by every domain module.
 *
 * `invoke` is the thin typed wrapper around Tauri's command bridge; `isTauri`
 * gates the browser-only fallback state that lets the Vite preview run with
 * no Rust backend. The helpers below are shared by those fallbacks.
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown };

export function isTauri(): boolean {
  return typeof window !== "undefined" && (window as TauriWindow).__TAURI_INTERNALS__ !== undefined;
}

export async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return tauriInvoke<T>(cmd, args);
}

/** Strip an optional `data:` prefix and compute the decoded byte length. */
export function base64ByteSize(base64Data: string): number {
  const raw = base64Data.includes(",") ? base64Data.slice(base64Data.indexOf(",") + 1) : base64Data;
  const clean = raw.replace(/\s/g, "");
  if (!clean) return 0;
  const padding = clean.endsWith("==") ? 2 : clean.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((clean.length * 3) / 4) - padding);
}

/** Best-effort text preview for base64 payloads (browser fallback only). */
export function tryDecodeTextPreview(base64Data: string): string {
  try {
    if (typeof atob !== "function") return "";
    const raw = base64Data.includes(",") ? base64Data.slice(base64Data.indexOf(",") + 1) : base64Data;
    return atob(raw);
  } catch {
    return "";
  }
}

/** Generate an id for a browser-fallback row (never used inside Tauri). */
export function uid(): string {
  return `mock-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}
