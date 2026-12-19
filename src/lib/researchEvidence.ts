/**
 * E01 verifiable research + E02 built-in browser evidence (pure, import-free).
 *
 * Honesty rules encoded here:
 * - A snippet is not a read; a cached copy is not a fresh read.
 * - Blocked/failed sources are never quoted as evidence.
 * - Stale and conflicting sources keep their badges in reports.
 * - Evidence, inference and missing coverage are separate sections.
 * - Private-tab browser captures are excluded until explicitly selected.
 */

export type SourceAccess = "read" | "snippet-only" | "cached" | "blocked" | "failed";
export type SourceBadge =
  | "read"
  | "snippet-only"
  | "cached"
  | "blocked"
  | "failed"
  | "stale"
  | "conflicting";
export type ClaimStance = "supports" | "opposes" | "neutral";

export interface ResearchSource {
  id: string;
  title: string;
  url: string;
  access: SourceAccess;
  /** Epoch ms (or ISO string) of fetch; null when never fetched. */
  fetchedAt: number | string | null;
  /** Epoch ms / ISO string after which the source is stale; null = rely on maxAgeMs. */
  expiresAt?: number | string | null;
  snippet?: string;
  passage?: string;
  /** Group key for conflict detection (same claim/topic across sources). */
  claimKey?: string | null;
  stance?: ClaimStance;
}

export type EvidenceKind = "evidence" | "inference" | "missing-coverage";

export interface EvidenceItem {
  id: string;
  sourceId: string | null;
  text: string;
  kind: EvidenceKind;
}

export interface SourceBadgeOptions {
  nowMs: number;
  /** Default freshness window when a source has no expiresAt. */
  maxAgeMs?: number;
}

export const DEFAULT_SOURCE_MAX_AGE_MS = 1000 * 60 * 60 * 24 * 30;

function toMs(v: number | string | null | undefined): number | null {
  if (v === null || v === undefined) return null;
  if (typeof v === "number") return Number.isFinite(v) ? v : null;
  const t = Date.parse(v);
  return Number.isFinite(t) ? t : null;
}

export function normalizeUrlForDedupe(raw: string): string {
  const trimmed = (raw ?? "").trim();
  if (!trimmed) return "";
  try {
    const u = new URL(trimmed);
    u.hash = "";
    for (const key of Array.from(u.searchParams.keys())) {
      if (/^utm_/i.test(key) || key === "fbclid" || key === "gclid") u.searchParams.delete(key);
    }
    u.hostname = u.hostname.toLowerCase();
    const path = u.pathname.length > 1 ? u.pathname.replace(/\/+$/, "") : u.pathname;
    const qs = u.searchParams.toString();
    return `${u.protocol}//${u.host}${path}${qs ? `?${qs}` : ""}`;
  } catch {
    return trimmed.toLowerCase().replace(/\/+$/, "");
  }
}

export function isStaleSource(source: ResearchSource, opts: SourceBadgeOptions): boolean {
  if (source.access === "blocked" || source.access === "failed") return false;
  const expires = toMs(source.expiresAt ?? null);
  if (expires !== null) return opts.nowMs > expires;
  const fetched = toMs(source.fetchedAt);
  if (fetched === null) return source.access === "cached" || source.access === "read";
  const maxAge = opts.maxAgeMs ?? DEFAULT_SOURCE_MAX_AGE_MS;
  return opts.nowMs - fetched > maxAge;
}

export interface ConflictDetection {
  conflictingIds: string[];
  groups: { claimKey: string; sourceIds: string[]; stances: ClaimStance[] }[];
}

/** Conflicts only among sources actually seen (read/cached/snippet), never blocked/failed. */
export function detectConflictingSources(sources: readonly ResearchSource[]): ConflictDetection {
  const byKey = new Map<string, ResearchSource[]>();
  for (const s of sources) {
    if (!s.claimKey) continue;
    if (s.access === "blocked" || s.access === "failed") continue;
    const list = byKey.get(s.claimKey) ?? [];
    list.push(s);
    byKey.set(s.claimKey, list);
  }
  const groups: ConflictDetection["groups"] = [];
  const conflictingIds: string[] = [];
  for (const [claimKey, list] of byKey) {
    const stances = Array.from(new Set(list.map((s) => s.stance ?? "neutral")));
    if (stances.includes("supports") && stances.includes("opposes")) {
      groups.push({ claimKey, sourceIds: list.map((s) => s.id), stances });
      conflictingIds.push(...list.map((s) => s.id));
    }
  }
  groups.sort((a, b) => a.claimKey.localeCompare(b.claimKey));
  return { conflictingIds: conflictingIds.sort(), groups };
}

/**
 * Badge precedence: blocked > failed > conflicting > stale > cached >
 * snippet-only > read. A blocked source is never upgraded by freshness.
 */
export function sourceBadge(
  source: ResearchSource,
  opts: SourceBadgeOptions & { conflictingIds?: ReadonlySet<string> | readonly string[] },
): SourceBadge {
  if (source.access === "blocked") return "blocked";
  if (source.access === "failed") return "failed";
  const ids = opts.conflictingIds;
  const conflicting = ids
    ? "has" in ids
      ? (ids as ReadonlySet<string>).has(source.id)
      : (ids as readonly string[]).includes(source.id)
    : false;
  if (conflicting) return "conflicting";
  if (isStaleSource(source, opts)) return "stale";
  return source.access;
}

export function sourceBadges(
  sources: readonly ResearchSource[],
  opts: SourceBadgeOptions,
): Record<string, SourceBadge> {
  const { conflictingIds } = detectConflictingSources(sources);
  const set = new Set(conflictingIds);
  const out: Record<string, SourceBadge> = {};
  for (const s of sources) out[s.id] = sourceBadge(s, { ...opts, conflictingIds: set });
  return out;
}

export function badgeLabel(badge: SourceBadge): string {
  switch (badge) {
    case "read": return "Read";
    case "snippet-only": return "Snippet only — not opened";
    case "cached": return "Cached copy";
    case "blocked": return "Blocked";
    case "failed": return "Fetch failed";
    case "stale": return "Stale";
    case "conflicting": return "Conflicting sources";
  }
}

/** full = read/cached & fresh; snippet = snippet-only; none = blocked/failed/stale-conflict caveat handled by caller badge. */
export function citationStrength(
  source: ResearchSource,
  opts: SourceBadgeOptions,
): "full" | "snippet" | "none" {
  if (source.access === "blocked" || source.access === "failed") return "none";
  if (isStaleSource(source, opts)) return "none";
  if (source.access === "snippet-only") return "snippet";
  return "full";
}

export interface ResearchCoverage {
  total: number;
  byBadge: Record<SourceBadge, number>;
  evidence: number;
  inference: number;
  missingCoverage: number;
  hasConflicts: boolean;
  hasBlocked: boolean;
  hasStale: boolean;
  hasSnippetOnly: boolean;
  citableCount: number;
}

export function summarizeCoverage(
  sources: readonly ResearchSource[],
  evidence: readonly EvidenceItem[],
  opts: SourceBadgeOptions,
): ResearchCoverage {
  const badges = sourceBadges(sources, opts);
  const byBadge: Record<SourceBadge, number> = {
    read: 0, "snippet-only": 0, cached: 0, blocked: 0, failed: 0, stale: 0, conflicting: 0,
  };
  for (const b of Object.values(badges)) byBadge[b] += 1;
  return {
    total: sources.length,
    byBadge,
    evidence: evidence.filter((e) => e.kind === "evidence").length,
    inference: evidence.filter((e) => e.kind === "inference").length,
    missingCoverage: evidence.filter((e) => e.kind === "missing-coverage").length,
    hasConflicts: byBadge.conflicting > 0,
    hasBlocked: byBadge.blocked > 0 || byBadge.failed > 0,
    hasStale: byBadge.stale > 0,
    hasSnippetOnly: byBadge["snippet-only"] > 0,
    citableCount: sources.filter((s) => citationStrength(s, opts) === "full").length,
  };
}

function escapeMdTitle(title: string): string {
  return title.replace(/\[/g, "\\[").replace(/\]/g, "\\]");
}

function sourceLink(s: ResearchSource): string {
  const title = escapeMdTitle(s.title.trim() || s.url || s.id);
  const url = s.url.trim();
  return url ? `[${title}](${url})` : title;
}

export interface CitationReportInput {
  title?: string;
  sources: readonly ResearchSource[];
  evidence?: readonly EvidenceItem[];
  nowMs: number;
  maxAgeMs?: number;
}

/**
 * Markdown citation report preserving links. Blocked/failed passages are
 * never quoted; snippet-only text is labelled; stale/conflicting badges show.
 */
export function buildCitationReport(input: CitationReportInput): string {
  const opts: SourceBadgeOptions = { nowMs: input.nowMs, maxAgeMs: input.maxAgeMs };
  const badges = sourceBadges(input.sources, opts);
  const byId = new Map(input.sources.map((s) => [s.id, s]));
  const evidence = input.evidence ?? [];
  const lines: string[] = [];
  lines.push(`# ${input.title?.trim() || "Research report"}`);
  lines.push("");
  for (const kind of ["evidence", "inference", "missing-coverage"] as EvidenceKind[]) {
    const heading =
      kind === "evidence" ? "Evidence" : kind === "inference" ? "Inference" : "Missing coverage";
    lines.push(`## ${heading}`, "");
    const items = evidence.filter((e) => e.kind === kind);
    if (items.length === 0) {
      lines.push(`- None recorded.`, "");
      continue;
    }
    for (const item of items) {
      const src = item.sourceId ? byId.get(item.sourceId) : undefined;
      const cite = src ? ` (${sourceLink(src)} — ${badgeLabel(badges[src.id] ?? src.access)})` : "";
      lines.push(`- ${item.text}${cite}`);
    }
    lines.push("");
  }
  lines.push("## Sources", "");
  if (input.sources.length === 0) lines.push("- None recorded.", "");
  for (const s of input.sources) {
    const badge = badges[s.id] ?? s.access;
    lines.push(`- ${sourceLink(s)} — ${badgeLabel(badge)}`);
    const quotable =
      s.access !== "blocked" && s.access !== "failed" && badge !== "stale";
    const quote = s.access === "read" || s.access === "cached" ? s.passage : s.snippet;
    if (quotable && quote?.trim()) {
      const label = s.access === "snippet-only" ? "Snippet: " : "";
      lines.push(`  - ${label}“${quote.trim()}”`);
    }
  }
  lines.push("");
  return lines.join("\n");
}

/* ------------------------------------------------------------------ */
/* E02: Built-in browser evidence capture                             */
/* ------------------------------------------------------------------ */

export type BrowserTabKind = "normal" | "private";
export type BrowserCaptureProvenance =
  | "built-in-browser-selection"
  | "built-in-browser-page"
  | "manual";

export interface BrowserEvidenceCapture {
  id: string;
  title: string;
  url: string;
  capturedAtMs: number;
  /** Selected passage text (may be empty for a page capture, never fabricated). */
  passage: string;
  provenance: BrowserCaptureProvenance;
  tabKind: BrowserTabKind;
  /** Private captures stay false until the user explicitly selects them. */
  explicitlyIncluded: boolean;
}

export interface CreateCaptureInput {
  id: string;
  title: string;
  url: string;
  passage?: string;
  provenance?: BrowserCaptureProvenance;
  tabKind?: BrowserTabKind;
  explicitlyIncluded?: boolean;
  capturedAtMs?: number;
}

export function createBrowserEvidenceCapture(
  input: CreateCaptureInput,
  nowMs?: number,
): BrowserEvidenceCapture {
  const tabKind = input.tabKind ?? "normal";
  return {
    id: input.id,
    title: input.title,
    url: input.url,
    capturedAtMs: input.capturedAtMs ?? nowMs ?? 0,
    passage: input.passage ?? "",
    provenance: input.provenance ?? "built-in-browser-selection",
    tabKind,
    // Explicit inclusion requested at creation only counts for private tabs
    // when the caller really passed it; normal tabs are naturally eligible.
    explicitlyIncluded: Boolean(input.explicitlyIncluded),
  };
}

/** Private-tab captures are ineligible until explicitly included. */
export function isBrowserEvidenceEligible(c: BrowserEvidenceCapture): boolean {
  return c.tabKind !== "private" || c.explicitlyIncluded;
}

export function selectBrowserEvidenceForInclusion(
  captures: readonly BrowserEvidenceCapture[],
): BrowserEvidenceCapture[] {
  return captures.filter(isBrowserEvidenceEligible);
}

export function explicitlyIncludeCapture(
  captures: readonly BrowserEvidenceCapture[],
  id: string,
): BrowserEvidenceCapture[] {
  return captures.map((c) => (c.id === id ? { ...c, explicitlyIncluded: true } : c));
}

export interface BrowserCaptureComparison {
  sameUrl: boolean;
  passageChanged: boolean;
  titleChanged: boolean;
  /** Positive when b is newer than a. */
  newest: "a" | "b" | "same";
}

export function compareBrowserEvidence(
  a: BrowserEvidenceCapture,
  b: BrowserEvidenceCapture,
): BrowserCaptureComparison {
  return {
    sameUrl: normalizeUrlForDedupe(a.url) === normalizeUrlForDedupe(b.url),
    passageChanged: a.passage.trim() !== b.passage.trim(),
    titleChanged: a.title.trim() !== b.title.trim(),
    newest: b.capturedAtMs > a.capturedAtMs ? "b" : a.capturedAtMs > b.capturedAtMs ? "a" : "same",
  };
}

/** Total order for sorting: capturedAtMs asc, then id (stable, deterministic). */
export function compareBrowserCaptureOrder(
  a: BrowserEvidenceCapture,
  b: BrowserEvidenceCapture,
): number {
  if (a.capturedAtMs !== b.capturedAtMs) return a.capturedAtMs - b.capturedAtMs;
  return a.id.localeCompare(b.id);
}

/**
 * Drops ineligible private captures, then keeps the newest capture per
 * normalized URL + passage key. Result sorted by capture order.
 */
export function dedupeBrowserEvidence(
  captures: readonly BrowserEvidenceCapture[],
): BrowserEvidenceCapture[] {
  const byKey = new Map<string, BrowserEvidenceCapture>();
  for (const c of captures) {
    if (!isBrowserEvidenceEligible(c)) continue;
    const key = `${normalizeUrlForDedupe(c.url)} ${c.passage.trim().toLowerCase()}`;
    const prev = byKey.get(key);
    if (!prev || compareBrowserCaptureOrder(c, prev) > 0) byKey.set(key, c);
  }
  return Array.from(byKey.values()).sort(compareBrowserCaptureOrder);
}
