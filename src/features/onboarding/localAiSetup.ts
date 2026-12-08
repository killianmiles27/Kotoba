import type { LocalAiProgressEvent } from "../../lib/types";

export const LOCAL_AI_DOWNLOAD_GB = 24.2;

export function formatLocalAiGb(gb: number): string {
  const size = Number.isFinite(gb) && gb > 0 ? gb : LOCAL_AI_DOWNLOAD_GB;
  return Number.isInteger(size) ? String(size) : size.toFixed(1);
}

export function localAiTransferText(progress: LocalAiProgressEvent | null): string {
  if (!progress || progress.total_bytes <= 0) return "";
  const completed = Math.min(progress.total_bytes, Math.max(progress.downloaded_bytes, 0));
  const bytes = `${(completed / 1e9).toFixed(1)} of ${formatLocalAiGb(progress.total_bytes / 1e9)} GB`;
  const speed = progress.speed_mbps > 0 ? ` · ${progress.speed_mbps.toFixed(1)} MB/s` : "";
  return bytes + speed;
}

export function localAiSetupMessage(error: unknown): string {
  const detail = error instanceof Error ? error.message : error;
  if (typeof detail === "string" && detail.trim()) {
    return detail.trim().replace(/^LOCAL_AI_[A-Z_]+:\s*/, "");
  }
  return "Local AI setup stopped. Try again to continue.";
}
