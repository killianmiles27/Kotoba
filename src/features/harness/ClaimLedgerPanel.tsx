import React, { useEffect, useMemo, useState } from "react";
import { AlertTriangle, Check, CheckCircle2, FileText, Hash, Presentation, Table2 } from "lucide-react";
import { listEvidenceSources, verifyClaimsLedger } from "../../lib/harnessIpc";
import { HashChip, SectionHeader, StatusPill, toneColor, type Tone } from "./harnessUi";

type ClaimStatusKey =
  | "verified"
  | "unsupported_claim"
  | "missing_source"
  | "quote_mismatch"
  | "numeric_mismatch"
  | "classification_leak";

interface RawAnchor {
  kind?: string;
  page?: number;
  paragraph_idx?: number;
  sheet?: string;
  cell_range?: string;
  slide_idx?: number;
  shape_id?: string;
  url?: string;
  offset?: number;
  bbox?: unknown;
  section?: string;
  pdf?: Partial<RawAnchor>;
  docx?: Partial<RawAnchor>;
  xlsx?: Partial<RawAnchor>;
  pptx?: Partial<RawAnchor>;
  url_anchor?: Partial<RawAnchor>;
  url_value?: Partial<RawAnchor>;
}

interface RawSource {
  source_hash?: string;
  sourceHash?: string;
  filename?: string;
  classification?: string;
  mime_type?: string;
}

interface RawVerdict {
  claim_id?: string;
  claimId?: string;
  claim_text?: string;
  status?: unknown;
  detail?: string;
  source_hash?: string;
  sourceHash?: string;
  anchor?: RawAnchor | string;
  quoted_span?: string;
  numeric_value?: number;
  unit?: string;
}

interface RawReport {
  verdicts?: RawVerdict[];
  leak_report?: {
    clean?: boolean;
    finding_count?: number;
    findings?: unknown[];
  } | null;
}

interface LedgerClaim {
  id: string;
  text: string;
  status: ClaimStatusKey;
  detail: string;
  sourceHash: string;
  anchor: RawAnchor;
  quote: string;
  numericValue: number | null;
  unit: string | null;
}

interface LedgerSource {
  hash: string;
  filename: string;
  classification: string;
  mimeType: string;
  text: string;
  numericValue: number | null;
  numericUnit: string | null;
}

const DEMO_MATTER_ID = "MATTER-CLAIMS-0148";

/** QA may explicitly opt into the frozen preview fixtures with `?harness=claims`. */
function isClaimsPreview(): boolean {
  if (typeof window === "undefined") return false;
  return new URLSearchParams(window.location.search).get("harness") === "claims";
}

const DEMO_SOURCES: LedgerSource[] = [
  {
    hash: "77df24111450212526fc939ffe6585ec40ff02f63fe85266aaf32a2be986de9f",
    filename: "2026_Compliance_Review.pdf",
    classification: "confidential",
    mimeType: "application/pdf",
    text: "p. 4 para 2 — All 148 submitted requests were reviewed within the 30-day statutory window. Completeness sampling confirmed 96.4% coverage.",
    numericValue: 148,
    numericUnit: "requests",
  },
  {
    hash: "d84e672aa7c18062af882e05db4d82533ffb4ffd247c5d5cb3a0d38f128449fc",
    filename: "Q3_Operations.xlsx",
    classification: "internal",
    mimeType: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    text: "Sheet1!D14 — Q3 remediation budget: $2.48M. Approved variance: 3.2%.",
    numericValue: 2.48,
    numericUnit: "M USD",
  },
  {
    hash: "efb68bb8dfaabe84477019eac347242533c247bbf53f826c8fd6f5b8de9c43f7",
    filename: "Board_Safety_Brief.pptx",
    classification: "confidential",
    mimeType: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    text: "Slide 3 — No unresolved high-severity findings after 12 September. Follow-up actions remain tracked in the register.",
    numericValue: 0,
    numericUnit: "findings",
  },
  {
    hash: "478642b328ad8756bfe6f519747d74eba03dd5d3d1394e81213a6f1000b3b24f",
    filename: "Airgap_Readiness_Memo.pdf",
    classification: "cui",
    mimeType: "application/pdf",
    text: "p. 7 para 1 — CUI air-gap controls are mandatory for transport-layer egress denial.",
    numericValue: null,
    numericUnit: null,
  },
];

const DEMO_CLAIMS: LedgerClaim[] = [
  {
    id: "CLM-1041",
    text: "All 148 submitted requests were reviewed within the 30-day statutory window.",
    status: "verified",
    detail: "Quote matches the immutable source span at p. 4 para 2; numeric tie-out passed.",
    sourceHash: DEMO_SOURCES[0].hash,
    anchor: { kind: "pdf", page: 4, paragraph_idx: 2, bbox: null },
    quote: "All 148 submitted requests were reviewed within the 30-day statutory window.",
    numericValue: 148,
    unit: "requests",
  },
  {
    id: "CLM-1042",
    text: "The Q3 remediation budget was approved at $2.91M in Sheet1!D14.",
    status: "unsupported_claim",
    detail: "The cited cell does not support the stated amount; source reports $2.48M.",
    sourceHash: DEMO_SOURCES[1].hash,
    anchor: { kind: "xlsx", sheet: "Sheet1", cell_range: "D14" },
    quote: "The Q3 remediation budget was approved at $2.91M.",
    numericValue: 2.91,
    unit: "M USD",
  },
  {
    id: "CLM-1043",
    text: "There were 0 unresolved high-severity findings after 12 September.",
    status: "verified",
    detail: "Slide 3 quote is verbatim and the zero-findings count ties out.",
    sourceHash: DEMO_SOURCES[2].hash,
    anchor: { kind: "pptx", slide_idx: 3, shape_id: "shape-7" },
    quote: "No unresolved high-severity findings after 12 September.",
    numericValue: 0,
    unit: "findings",
  },
  {
    id: "CLM-1044",
    text: "CUI air-gap controls were disabled for this workflow.",
    status: "classification_leak",
    detail: "Blocked: claim cites a CUI source above the output classification boundary.",
    sourceHash: DEMO_SOURCES[3].hash,
    anchor: { kind: "pdf", page: 7, paragraph_idx: 1, bbox: null },
    quote: "CUI air-gap controls are mandatory for transport-layer egress denial.",
    numericValue: null,
    unit: null,
  },
  {
    id: "CLM-1045",
    text: "External counsel confirmed a settlement ceiling of $4.2M.",
    status: "missing_source",
    detail: "Blocked: cited source_hash is absent from this matter's permitted evidence pool.",
    sourceHash: "39923e623e8d436054acabb7bb772fada3b6bae9d5b5899461e3c2e958cf49a2",
    anchor: { kind: "pdf", page: 2, paragraph_idx: 4, bbox: null },
    quote: "External counsel confirmed a settlement ceiling of $4.2M.",
    numericValue: 4.2,
    unit: "M USD",
  },
];

const STATUS_META: Record<ClaimStatusKey, { label: string; tone: Tone }> = {
  verified: { label: "Verified", tone: "success" },
  unsupported_claim: { label: "Unsupported Claim", tone: "warning" },
  missing_source: { label: "Missing Source", tone: "warning" },
  quote_mismatch: { label: "Quote Mismatch", tone: "warning" },
  numeric_mismatch: { label: "Numeric Mismatch", tone: "warning" },
  classification_leak: { label: "Classification Leak", tone: "danger" },
};

function stringValue(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === "string" && value.trim()) return value.trim();
    if (typeof value === "number" && Number.isFinite(value)) return String(value);
  }
  return undefined;
}

function normalizeStatus(value: unknown, fallback: ClaimStatusKey): ClaimStatusKey {
  const key = stringValue(value)
    ?.replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/[\s-]+/g, "_")
    .toLowerCase();
  const known: ClaimStatusKey[] = [
    "verified",
    "unsupported_claim",
    "missing_source",
    "quote_mismatch",
    "numeric_mismatch",
    "classification_leak",
  ];
  return known.find((status) => status === key) ?? fallback;
}

function normalizeAnchor(value: unknown, fallback: RawAnchor): RawAnchor {
  if (value && typeof value === "object") {
    const anchor = value as RawAnchor;
    if (stringValue(anchor.kind)) return anchor;
    // harnessTypes represents Rust's externally tagged enum as a single-key
    // object such as `{ pdf: { page: 4, paragraph_idx: 2 } }`.
    const nested = (anchor as unknown as Record<string, unknown>);
    for (const kind of ["pdf", "docx", "xlsx", "pptx", "url"]) {
      const body = nested[kind];
      if (body && typeof body === "object") {
        return { ...(body as RawAnchor), kind };
      }
    }
  }
  return fallback;
}

function formatAnchor(anchor: RawAnchor): string {
  const kind = stringValue(anchor.kind)?.toLowerCase() ?? "";
  if (kind === "pdf" || kind === "docx") {
    const paragraph = stringValue(anchor.paragraph_idx) ?? "0";
    if (kind === "pdf") {
      return `p. ${stringValue(anchor.page) ?? "1"} para ${paragraph}`;
    }
    return `para ${paragraph}`;
  }
  if (kind === "xlsx") {
    return `${stringValue(anchor.sheet) ?? "Sheet1"}!${stringValue(anchor.cell_range) ?? "A1"}`;
  }
  if (kind === "pptx") {
    return `Slide ${stringValue(anchor.slide_idx) ?? "1"}`;
  }
  if (kind === "url") {
    return stringValue(anchor.url)?.replace(/^https?:\/\//, "") ?? "URL anchor";
  }
  return "Source anchor";
}

function anchorIcon(anchor: RawAnchor, size: number): React.ReactNode {
  const kind = stringValue(anchor.kind)?.toLowerCase() ?? "";
  if (kind === "xlsx") return <Table2 size={size} aria-hidden />;
  if (kind === "pptx") return <Presentation size={size} aria-hidden />;
  if (kind === "pdf" || kind === "docx" || kind === "url") return <FileText size={size} aria-hidden />;
  return <Hash size={size} aria-hidden />;
}

function normalizeSources(input: unknown, preview: boolean): LedgerSource[] {
  if (!Array.isArray(input)) return preview ? DEMO_SOURCES : [];
  const sources = input
    .map((entry): LedgerSource | null => {
      if (!entry || typeof entry !== "object") return null;
      const raw = entry as RawSource;
      const hash = stringValue(raw.source_hash, raw.sourceHash);
      if (!hash) return null;
      const demo = preview ? DEMO_SOURCES.find((source) => source.hash === hash) : undefined;
      return {
        hash,
        filename: stringValue(raw.filename) ?? demo?.filename ?? "immutable-source.bin",
        classification: stringValue(raw.classification) ?? demo?.classification ?? "internal",
        mimeType: stringValue(raw.mime_type) ?? demo?.mimeType ?? "application/octet-stream",
        text:
          demo?.text ??
          "Hash-only evidence view: the verifier binds the quoted span to this immutable source snapshot.",
        numericValue: demo?.numericValue ?? null,
        numericUnit: demo?.numericUnit ?? null,
      };
    })
    .filter((source): source is LedgerSource => source !== null);
  return sources;
}

function normalizeClaims(input: unknown, preview: boolean): LedgerClaim[] {
  const report = (input && typeof input === "object" ? input : {}) as RawReport;
  const verdicts = Array.isArray(report.verdicts) ? report.verdicts : [];
  if (!verdicts.length) return preview ? DEMO_CLAIMS.map((claim) => ({ ...claim })) : [];
  return verdicts.map((verdict, index) => {
    const id = stringValue(verdict.claim_id, verdict.claimId) ?? `claim-${index + 1}`;
    const template = preview
      ? DEMO_CLAIMS.find((claim) => claim.id === id) ?? DEMO_CLAIMS[index % DEMO_CLAIMS.length]
      : undefined;
    const status = normalizeStatus(verdict.status, template?.status ?? "unsupported_claim");
    const numeric = typeof verdict.numeric_value === "number" ? verdict.numeric_value : template?.numericValue ?? null;
    return {
      id,
      text: stringValue(verdict.claim_text) ?? template?.text ?? `Claim ${id}`,
      status,
      detail: stringValue(verdict.detail) ?? template?.detail ?? STATUS_META[status].label,
      sourceHash: stringValue(verdict.source_hash, verdict.sourceHash) ?? template?.sourceHash ?? "",
      anchor: normalizeAnchor(verdict.anchor, template?.anchor ?? {}),
      quote: stringValue(verdict.quoted_span) ?? template?.quote ?? "",
      numericValue: numeric,
      unit: stringValue(verdict.unit) ?? template?.unit ?? null,
    };
  });
}

function leakCountFrom(input: unknown): number {
  const report = (input && typeof input === "object" ? input : {}) as RawReport;
  const leakReport = report.leak_report;
  if (!leakReport) return 0;
  if (typeof leakReport.finding_count === "number") return leakReport.finding_count;
  return Array.isArray(leakReport.findings) ? leakReport.findings.length : 0;
}

function highlightedQuote(text: string, quote: string): React.ReactNode {
  const needle = quote.trim();
  if (!needle) return text;
  const index = text.toLowerCase().indexOf(needle.toLowerCase());
  if (index < 0) {
    return (
      <>
        <mark
          className="rounded-[4px] px-[4px] py-[1px]"
          style={{
            color: "var(--warning)",
            backgroundColor: "color-mix(in srgb, var(--warning) 18%, transparent)",
          }}
        >
          {needle}
        </mark>
        <span style={{ color: "var(--warning)" }}> — not verbatim at anchored span</span>
      </>
    );
  }
  return (
    <>
      {text.slice(0, index)}
      <mark
        className="rounded-[4px] px-[4px] py-[1px]"
        style={{
          color: "var(--ink)",
          backgroundColor: "color-mix(in srgb, var(--focus-ring) 32%, transparent)",
          boxShadow: "0 0 0 1px var(--focus-ring)",
        }}
      >
        {text.slice(index, index + needle.length)}
      </mark>
      {text.slice(index + needle.length)}
    </>
  );
}

export const ClaimLedgerPanel: React.FC<{ matterId?: string }> = ({ matterId }) => {
  const preview = isClaimsPreview();
  const matterKey = matterId?.trim() || (preview ? DEMO_MATTER_ID : "workspace");
  const [sources, setSources] = useState<LedgerSource[]>(preview ? DEMO_SOURCES : []);
  const [claims, setClaims] = useState<LedgerClaim[]>(() =>
    preview ? DEMO_CLAIMS.map((claim) => ({ ...claim })) : [],
  );
  const [leaks, setLeaks] = useState(0);
  const [selectedId, setSelectedId] = useState(preview ? DEMO_CLAIMS[0].id : "");
  const [loading, setLoading] = useState(true);
  const [usingFallback, setUsingFallback] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      setLoading(true);
      try {
        const [sourceResult, reportResult] = await Promise.all([
          listEvidenceSources(matterKey),
          (verifyClaimsLedger as unknown as (input: Record<string, unknown>) => Promise<unknown>)({
            matter_id: matterKey,
            classification: "internal",
            claims: [],
            output_text: "",
          }),
        ]);
        if (cancelled) return;
        const backendSources = Array.isArray(sourceResult) ? sourceResult : [];
        const backendVerdicts = (reportResult as RawReport | null)?.verdicts;
        const hasBackendClaims = Array.isArray(backendVerdicts) && backendVerdicts.length > 0;
        const hasBackendLedger = backendSources.length > 0 && hasBackendClaims;
        const nextSources = hasBackendLedger
          ? normalizeSources(backendSources, false)
          : preview
            ? DEMO_SOURCES
            : [];
        const nextClaims = hasBackendLedger
          ? normalizeClaims(reportResult, false)
          : preview
            ? DEMO_CLAIMS.map((claim) => ({ ...claim }))
            : [];
        setSources(nextSources);
        setClaims(nextClaims);
        setLeaks(hasBackendLedger ? leakCountFrom(reportResult) : 0);
        setUsingFallback(!hasBackendLedger);
        setSelectedId((current) =>
          nextClaims.some((claim) => claim.id === current) ? current : nextClaims[0]?.id ?? "",
        );
      } catch {
        if (cancelled) return;
        setSources(preview ? DEMO_SOURCES : []);
        setClaims(preview ? DEMO_CLAIMS.map((claim) => ({ ...claim })) : []);
        setSelectedId(preview ? DEMO_CLAIMS[0].id : "");
        setLeaks(0);
        setUsingFallback(true);
      } finally {
        if (!cancelled) setLoading(false);
      }
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [matterKey, preview]);

  const selectedClaim = useMemo(
    () => claims.find((claim) => claim.id === selectedId) ?? claims[0] ?? null,
    [claims, selectedId],
  );
  const total = claims.length;
  const verified = claims.filter((claim) => claim.status === "verified").length;
  const amber = claims.filter((claim) => STATUS_META[claim.status].tone === "warning").length;

  const header = (
    <header
      className="flex shrink-0 flex-wrap items-center justify-between gap-[8px] px-[14px] py-[10px]"
      style={{ borderBottom: "1px solid var(--border)", backgroundColor: "var(--surface)" }}
    >
      <div className="flex min-w-0 items-center gap-[8px]">
        <Hash size={15} style={{ color: "var(--accent)" }} aria-hidden />
        <SectionHeader as="h2" className="truncate text-[13px] leading-[18px] font-semibold tracking-[0.02em]">
          Claim Ledger
        </SectionHeader>
        <span
          className="truncate rounded-full px-[8px] py-[2px] font-mono text-[10px]"
          style={{
            color: "var(--muted)",
            backgroundColor: "var(--surface-2)",
            border: "1px solid var(--border)",
          }}
          title={matterKey}
        >
          {matterKey}
        </span>
      </div>
      <span className="shrink-0 text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
        {loading ? "Verifying ledger…" : usingFallback ? "Workspace evidence pool" : "Deterministic verification"}
      </span>
    </header>
  );

  const summaryCards = (
    <div
      className="grid shrink-0 grid-cols-2 gap-[8px] px-[14px] py-[12px] md:grid-cols-4"
      style={{ borderBottom: "1px solid var(--border)" }}
    >
      <SummaryCard label="Total Claims" value={total} testId="claim-total" />
      <SummaryCard label="Verified" value={verified} testId="claim-verified" tone="success" />
      <SummaryCard
        label="Amber Warnings"
        value={amber}
        testId="claim-warnings"
        tone="warning"
        caption="Unsupported / Missing Source"
      />
      <SummaryCard label="Cross-Matter Leaks" value={leaks} testId="claim-leaks" tone={leaks ? "danger" : "success"} />
    </div>
  );

  if (!selectedClaim) {
    return (
      <section
        data-testid="claim-ledger-panel"
        aria-label="Claim Ledger"
        className="flex h-full min-h-0 w-full min-w-0 flex-col overflow-hidden rounded-[12px]"
        style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)", color: "var(--ink)" }}
      >
        {header}
        {summaryCards}
        <div className="flex min-h-0 flex-1 items-center justify-center p-[20px]">
          <div
            data-testid="claim-ledger-empty"
            className="flex max-w-[420px] flex-col items-center gap-[8px] rounded-[10px] px-[20px] py-[18px] text-center"
            style={{ backgroundColor: "var(--surface)", border: "1px dashed var(--border-strong)" }}
          >
            <CheckCircle2 size={18} style={{ color: "var(--success)" }} aria-hidden />
            <p className="text-[12.5px] leading-[18px] font-medium" style={{ color: "var(--ink)" }}>
              No verified claims yet — run a research or drafting task to populate the Evidence Ledger
            </p>
            <p className="text-[11px] leading-[16px]" style={{ color: "var(--muted)" }}>
              Verified source spans and numeric tie-outs appear here after a live task completes.
            </p>
          </div>
        </div>
      </section>
    );
  }

  const boundSource = sources.find((source) => source.hash === selectedClaim.sourceHash);
  const statusMeta = STATUS_META[selectedClaim.status];
  const anchorLabel = formatAnchor(selectedClaim.anchor);
  const sourceText = boundSource?.text ?? "This source_hash is not present in the matter's immutable evidence pool.";
  const classification = boundSource?.classification ?? "unverified";
  const expected = selectedClaim.numericValue;
  const observed = boundSource?.numericValue ?? null;
  const numericMatches =
    expected !== null && observed !== null && Math.abs(expected - observed) < 1e-6 && selectedClaim.status === "verified";
  const numericTone: Tone = selectedClaim.status === "classification_leak" || !boundSource
    ? "danger"
    : numericMatches || (expected === null && observed === null)
      ? "success"
      : "warning";
  const numericLabel = selectedClaim.status === "classification_leak"
    ? "BLOCKED — CLASSIFICATION BOUNDARY"
    : !boundSource
      ? "UNAVAILABLE — SOURCE NOT BOUND"
      : expected === null && observed === null
        ? "NOT A NUMERIC CLAIM"
        : numericMatches
          ? "PASS — VALUES TIE OUT"
          : "MISMATCH — REVIEW REQUIRED";

  return (
    <section
      data-testid="claim-ledger-panel"
      aria-label="Claim Ledger"
      className="flex h-full min-h-0 w-full min-w-0 flex-col overflow-hidden rounded-[12px]"
      style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)", color: "var(--ink)" }}
    >
      {header}

      {summaryCards}

      <div className="grid min-h-0 flex-1 grid-cols-1 gap-[12px] overflow-y-auto p-[14px] lg:grid-cols-[minmax(0,0.92fr)_minmax(0,1.08fr)] lg:overflow-hidden">
        <div className="flex min-h-[300px] min-w-0 flex-col overflow-hidden rounded-[10px] lg:min-h-0">
          <div
            className="flex shrink-0 items-center justify-between gap-[8px] px-[12px] py-[8px]"
            style={{ borderBottom: "1px solid var(--border)", backgroundColor: "var(--surface-2)" }}
          >
            <span className="text-[11px] font-semibold tracking-[0.08em]" style={{ color: "var(--ink-secondary)" }}>
              CLAIM LEDGER
            </span>
            <span className="text-[11px]" style={{ color: "var(--muted)" }}>
              {total} bindings
            </span>
          </div>
          <div className="min-h-0 flex-1 space-y-[8px] overflow-y-auto p-[10px]">
            {claims.map((claim) => {
              const meta = STATUS_META[claim.status];
              const selected = claim.id === selectedClaim.id;
              return (
                <button
                  key={claim.id}
                  type="button"
                  data-testid="claim-item"
                  data-claim-id={claim.id}
                  data-status={claim.status}
                  aria-pressed={selected}
                  onClick={() => setSelectedId(claim.id)}
                  className="block w-full min-w-0 rounded-[8px] px-[10px] py-[9px] text-left focus:outline-none"
                  style={{
                    backgroundColor: selected ? "var(--surface-hover)" : "var(--surface)",
                    border: `1px solid ${selected ? "var(--accent)" : "var(--border)"}`,
                    boxShadow: selected ? "0 0 0 1px color-mix(in srgb, var(--accent) 35%, transparent)" : "none",
                  }}
                >
                  <div className="flex flex-wrap items-center gap-[6px]">
                    <StatusPill
                      tone={meta.tone}
                      toneBackground="var(--surface-solid)"
                      toneBorder="shorthand"
                      className="inline-flex shrink-0 items-center rounded-full px-[8px] py-[2px] text-[10px] font-semibold"
                    >
                      {meta.label}
                    </StatusPill>
                    <span
                      className="inline-flex min-w-0 items-center gap-[4px] rounded-full px-[7px] py-[2px] font-mono text-[10px]"
                      style={{
                        color: "var(--ink-secondary)",
                        backgroundColor: "var(--surface-2)",
                        border: "1px solid var(--border)",
                      }}
                    >
                      <span className="shrink-0">{anchorIcon(claim.anchor, 10)}</span>
                      <span className="truncate">{formatAnchor(claim.anchor)}</span>
                    </span>
                    <span className="ml-auto shrink-0 font-mono text-[10px]" style={{ color: "var(--muted)" }}>
                      {claim.id}
                    </span>
                  </div>
                  <p
                    className="mt-[7px] break-words text-[12.5px] leading-[18px] font-medium"
                    style={{ color: "var(--ink)", overflowWrap: "anywhere" }}
                  >
                    {claim.text}
                  </p>
                </button>
              );
            })}
          </div>
        </div>

        <div
          data-testid="claim-source-viewer"
          className="flex min-h-[360px] min-w-0 flex-col overflow-hidden rounded-[10px] lg:min-h-0"
          style={{ backgroundColor: "var(--surface)", border: "1px solid var(--border)" }}
        >
          <div
            className="flex shrink-0 flex-wrap items-center justify-between gap-[8px] px-[12px] py-[8px]"
            style={{ borderBottom: "1px solid var(--border)", backgroundColor: "var(--surface-2)" }}
          >
            <span className="text-[11px] font-semibold tracking-[0.08em]" style={{ color: "var(--ink-secondary)" }}>
              BOUND IMMUTABLE SOURCE
            </span>
            <StatusPill
              tone={statusMeta.tone}
              toneBackground="var(--surface-solid)"
              toneBorder="shorthand"
              className="inline-flex items-center gap-[5px] rounded-full px-[8px] py-[2px] font-mono text-[10px]"
            >
              {statusMeta.tone === "success" ? <Check size={10} aria-hidden /> : <AlertTriangle size={10} aria-hidden />}
              {statusMeta.label}
            </StatusPill>
          </div>

          <div className="min-h-0 flex-1 space-y-[12px] overflow-y-auto p-[12px]">
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-[8px]">
                <span className="min-w-0 break-all text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
                  {boundSource?.filename ?? "Source unavailable in evidence pool"}
                </span>
                <span
                  className="shrink-0 rounded-full px-[8px] py-[2px] font-mono text-[10px] uppercase"
                  style={{
                    color: classification === "cui" ? "var(--danger)" : "var(--accent)",
                    border: `1px solid ${classification === "cui" ? "var(--danger)" : "var(--accent)"}`,
                    backgroundColor: "var(--surface-2)",
                  }}
                >
                  {classification}
                </span>
              </div>
              <div
                className="mt-[7px] flex min-w-0 items-center gap-[8px] overflow-x-auto rounded-[6px] px-[8px] py-[6px]"
                style={{ backgroundColor: "var(--code-bg)", border: "1px solid var(--border)" }}
              >
                <Hash size={12} className="shrink-0" style={{ color: "var(--muted)" }} aria-hidden />
                <HashChip
                  as="code"
                  data-testid="claim-source-hash"
                  className="whitespace-nowrap font-mono text-[10.5px]"
                  style={{ color: "var(--ink-secondary)" }}
                  hash={selectedClaim.sourceHash}
                  truncate={false}
                  label="source_hash: "
                />
              </div>
              <div className="mt-[6px] flex flex-wrap items-center gap-[8px] text-[11px]" style={{ color: "var(--muted)" }}>
                <span>SHA-256 · immutable snapshot</span>
                <span aria-hidden>·</span>
                <span>{anchorLabel}</span>
                <span aria-hidden>·</span>
                <span className="break-all">{boundSource?.mimeType ?? "unbound"}</span>
              </div>
            </div>

            <div
              className="rounded-[8px] px-[10px] py-[8px]"
              style={{
                backgroundColor: `color-mix(in srgb, ${toneColor(statusMeta.tone)} 10%, var(--surface-solid))`,
                border: `1px solid color-mix(in srgb, ${toneColor(statusMeta.tone)} 42%, var(--border))`,
              }}
            >
              <div className="flex items-start gap-[7px]">
                {statusMeta.tone === "success" ? (
                  <CheckCircle2 size={12} className="mt-[2px] shrink-0" style={{ color: "var(--success)" }} aria-hidden />
                ) : (
                  <AlertTriangle size={12} className="mt-[2px] shrink-0" style={{ color: toneColor(statusMeta.tone) }} aria-hidden />
                )}
                <p className="min-w-0 break-words text-[11.5px] leading-[16px]" style={{ color: "var(--ink-secondary)" }}>
                  {selectedClaim.detail}
                </p>
              </div>
            </div>

            <div>
              <SectionHeader
                as="h3"
                className="mb-[5px] text-[10.5px] font-semibold tracking-[0.08em]"
                style={{ color: "var(--ink-secondary)" }}
              >
                ANCHORED QUOTE SPAN
              </SectionHeader>
              <p
                data-testid="claim-quote"
                className="min-w-0 rounded-[8px] px-[10px] py-[9px] text-[12px] leading-[19px]"
                style={{
                  color: "var(--ink)",
                  backgroundColor: "var(--surface-2)",
                  border: "1px solid var(--border)",
                  overflowWrap: "anywhere",
                }}
              >
                {highlightedQuote(sourceText, selectedClaim.quote)}
              </p>
            </div>

            <div>
              <SectionHeader
                as="h3"
                className="mb-[5px] text-[10.5px] font-semibold tracking-[0.08em]"
                style={{ color: "var(--ink-secondary)" }}
              >
                NUMERIC TIE-OUT CHECK
              </SectionHeader>
              <div
                data-testid="claim-numeric-tie-out"
                className="rounded-[8px] px-[10px] py-[9px]"
                style={{
                  backgroundColor: "var(--surface-2)",
                  border: "1px solid var(--border)",
                }}
              >
                <div className="flex flex-wrap items-center gap-x-[16px] gap-y-[6px] text-[11.5px]">
                  <span style={{ color: "var(--muted)" }}>
                    Claim: <strong style={{ color: "var(--ink)" }}>{expected ?? "—"} {selectedClaim.unit ?? ""}</strong>
                  </span>
                  <span style={{ color: "var(--muted)" }}>
                    Source: <strong style={{ color: "var(--ink)" }}>{observed ?? "—"} {boundSource?.numericUnit ?? ""}</strong>
                  </span>
                </div>
                <div
                  className="mt-[8px] flex items-center gap-[6px] font-mono text-[10.5px] font-semibold"
                  style={{ color: toneColor(numericTone) }}
                >
                  {numericTone === "success" ? <Check size={12} aria-hidden /> : <AlertTriangle size={12} aria-hidden />}
                  {numericLabel}
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </section>
  );
};

interface SummaryCardProps {
  label: string;
  value: number;
  testId: string;
  tone?: Tone;
  caption?: string;
}

const SummaryCard: React.FC<SummaryCardProps> = ({ label, value, testId, tone, caption }) => {
  const color = tone ? toneColor(tone) : "var(--ink)";
  return (
    <div
      className="min-w-0 rounded-[8px] px-[10px] py-[8px]"
      style={{ backgroundColor: "var(--surface-2)", border: "1px solid var(--border)" }}
    >
      <div className="truncate text-[10px] font-semibold tracking-[0.06em]" style={{ color: "var(--muted)" }}>
        {label}
      </div>
      <div data-testid={testId} className="mt-[2px] text-[19px] leading-[23px] font-semibold" style={{ color }}>
        {value}
      </div>
      {caption ? (
        <div className="truncate text-[9.5px]" style={{ color: "var(--muted)" }} title={caption}>
          {caption}
        </div>
      ) : null}
    </div>
  );
};
