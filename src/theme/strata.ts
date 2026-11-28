/**
 * Apsis ASCII Strata & Deterministic PRNG Utilities
 * Shared by SaturnAsciiCanvas, TelemetryBar, Titlebar, and loaders.
 */

export const STRATA_RAMP = [" ", ".", ":", "-", "=", "+", "*", "#", "%", "@"] as const;

/** FNV-1a 32-bit hash over UTF-8 string for deterministic conversation sky seeds. */
export function fnv1a32(input: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/** Deterministic mulberry32 PRNG returning [0, 1). */
export function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Deterministic saturating star count curve for a conversation's turn depth. */
export function computeStarCount(turns: number, artifacts = 0): number {
  const safeTurns = Math.max(0, turns);
  const accreted = Math.floor(220 * (1 - Math.exp(-safeTurns / 18)));
  const artifactBonus = Math.min(24, Math.max(0, artifacts) * 4);
  return 14 + accreted + artifactBonus;
}

/** Generates a moving ASCII strata wave string (replaces generic spinners). */
export function strataWave(step: number, length = 9): string {
  const wave = [".", ":", "-", "=", "+", "=", "-", ":", "."];
  let out = "";
  for (let i = 0; i < length; i++) {
    const idx = ((i - step) % wave.length + wave.length) % wave.length;
    out += wave[idx];
  }
  return out;
}
