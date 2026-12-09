import React, { Suspense, lazy, memo, useMemo, useRef, useState } from "react";
import { Table2, BarChart3, ArrowUpDown, ArrowDown, ArrowUp } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { useOnScreen } from "./useOnScreen";
import type { ChartSeries, ChartWidgetSpec } from "./ChartBody";

interface TableWidgetSpec {
  type: "table";
  title?: string;
  columns: string[];
  rows: (string | number)[][];
}

type WidgetSpec = ChartWidgetSpec | TableWidgetSpec;

/* Why these two are lazy:
   `recharts` (≈145 KB gzip) and `mermaid` (≈1.45 MB gzip) are the two heaviest
   things the chat path can reach. Once this module imported them directly, the
   ChatThread chunk statically required both vendor chunks, so merely opening a
   conversation downloaded and parsed them — before any paragraph of text had a
   chance to paint. Splitting them into their own lazy boundaries means a plain
   text answer touches neither, and a chart or diagram pays for exactly the one
   library it needs, only when that block is near the viewport. */
const loadChartBody = () =>
  import("./ChartBody").then((m) => ({ default: m.ChartBody }));
const loadMermaidBody = () =>
  import("./MermaidBlockBody").then((m) => ({ default: m.MermaidBlockBody }));

const ChartBody = lazy(loadChartBody);
const MermaidBody = lazy(loadMermaidBody);

/* A hashed chunk can 404 after a deploy (or a flaky network can drop it). Without
   a boundary that rejection unmounts the whole thread, so each heavy block owns
   its own failure surface and keeps the source/JSON usable. */
class ChunkBoundary extends React.Component<
  { children: React.ReactNode; fallback: React.ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/* --- Malformed-widget hardening -------------------------------------------------
   LLM-emitted widget JSON is untrusted-shaped: it can be truncated mid-stream,
   omit fields, or use the wrong JSON types (e.g. `"rows": "oops"`). Rendering
   such a payload must never throw into the thread. The helpers below classify
   unknown parsed JSON, the `useMemo` below validates the structural shape
   before anything renders, and anything that fails validation falls back to
   `InvalidWidgetCard` -- a non-crashing notice card that keeps the raw source
   visible/copyable, mirroring the mermaid source-card contract. */
type UnknownRecord = Record<string, unknown>;

function isPlainRecord(value: unknown): value is UnknownRecord {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Safe cell/datum values: primitives JSON can carry flat. Objects/arrays in a
    cell or datum are what make downstream `.map`/recharts rendering explode,
    so they fail validation instead. */
function isSafeCell(value: unknown): boolean {
  return (
    value === null ||
    value === undefined ||
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  );
}

function normalizeCell(value: unknown): string | number {
  if (value === null || value === undefined) return "";
  if (typeof value === "boolean") return String(value);
  // Callers only pass values already checked with isSafeCell.
  return value as string | number;
}

/** Code/notice fallback for malformed, incomplete, or failed widgets. Shows
    the raw source (when there is any) so the reader never loses the data. */
const InvalidWidgetCard: React.FC<{ raw: string; message: string }> = ({ raw, message }) => {
  const source = typeof raw === "string" ? raw : "";
  return (
    <div
      className="my-[16px] overflow-hidden rounded-[10px]"
      style={{ backgroundColor: "var(--code-bg)", border: "1px solid var(--border)" }}
      data-testid="kotoba-widget-invalid"
    >
      <div
        className="flex flex-wrap items-center gap-[7px] px-[12px] py-[8px]"
        style={{ backgroundColor: "var(--surface-solid)", borderBottom: "1px solid var(--border)" }}
      >
        <BarChart3 className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--danger)" }} aria-hidden="true" />
        <span
          className="font-mono-code text-[10.5px] leading-[14px] uppercase tracking-[0.08em]"
          style={{ color: "var(--danger)" }}
          role="status"
        >
          Widget unavailable
        </span>
        <span className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
          {message}
        </span>
      </div>
      {source.trim() ? (
        <pre className="font-mono-code max-h-[320px] overflow-auto p-[12px] text-[12.5px] leading-[19px]">
          <code>{source}</code>
        </pre>
      ) : null}
    </div>
  );
};

/* Local boundary around the whole widget render: validation keeps malformed
   JSON out, but any residual render-time throw (recharts internals, an exotic
   payload shape, a store error) is contained here as a notice card instead of
   unmounting the surrounding thread. Resets when `raw` changes so a later,
   well-formed widget in the same slot can render again. */
class WidgetErrorBoundary extends React.Component<
  { children: React.ReactNode; raw: string },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: unknown, info: React.ErrorInfo) {
    console.error("[Kotoba] Widget render failed; showing widget source instead.", error, info);
  }

  componentDidUpdate(prevProps: { raw: string }) {
    if (prevProps.raw !== this.props.raw && this.state.failed) {
      this.setState({ failed: false });
    }
  }

  render() {
    return this.state.failed ? (
      <InvalidWidgetCard raw={this.props.raw} message="render error - source shown instead" />
    ) : (
      this.props.children
    );
  }
}

/** Shared frame chrome so placeholders and real widgets occupy identical space. */
const FRAME_STYLE: React.CSSProperties = {
  backgroundColor: "var(--surface-solid)",
  border: "1px solid var(--border)",
  boxShadow: "var(--shadow-sheet)",
};

const PLOT_BOX_CLASS = "h-[240px] w-full px-[8px] pb-[8px] pt-[12px]";

/** Placeholder that reserves the real plot area: no layout shift when the
    chart chunk lands, and a polite status for screen readers instead of a
    silent 240px hole. */
const ChartPending: React.FC<{ label: string }> = ({ label }) => (
  <div
    className={`${PLOT_BOX_CLASS} flex items-center justify-center`}
    data-testid="kotoba-chart-pending"
    role="status"
    aria-live="polite"
    aria-busy="true"
  >
    <span
      className="font-mono-code text-[10.5px] leading-[14px] uppercase tracking-[0.08em]"
      style={{ color: "var(--muted)" }}
    >
      {label}
    </span>
  </div>
);

/** Same visual contract as the rendered diagram card, showing the source the
    reader can still copy if the diagram never arrives. */
const MermaidSourceCard: React.FC<{ code: string; failed: boolean; waiting: boolean }> = ({
  code,
  failed,
  waiting,
}) => (
  <div
    className="my-[16px] overflow-hidden rounded-[10px]"
    style={{
      backgroundColor: "var(--code-bg)",
      border: `1px solid ${failed ? "var(--danger)" : "var(--border)"}`,
    }}
    data-testid="kotoba-mermaid-pending"
    data-state={failed ? "failed" : waiting ? "waiting" : "rendering"}
  >
    <div
      className="flex h-[30px] items-center gap-[7px] px-[12px]"
      style={{
        backgroundColor: "var(--surface-solid)",
        borderBottom: "1px solid var(--border)",
      }}
    >
      <span
        className="h-[2px] w-[12px] rounded-full"
        style={{ backgroundColor: "var(--studio-design)" }}
        aria-hidden="true"
      />
      <span
        className="font-mono-code text-[10.5px] leading-[14px] uppercase tracking-[0.08em]"
        style={{ color: failed ? "var(--danger)" : "var(--muted)" }}
        role="status"
        aria-live="polite"
      >
        {failed ? "diagram source" : waiting ? "diagram" : "rendering diagram"}
      </span>
    </div>
    <pre className="font-mono-code overflow-x-auto p-[12px] text-[12.5px] leading-[19px]">
      {code}
    </pre>
  </div>
);

// Granular selectors: the whole-store form (useKotobaStore() with no
// selector) re-renders every widget on every streaming store flush. Each
// selector returns a stable action / primitive, so unrelated store changes
// (including 60fps stream deltas) never re-render this component. memo()
// below additionally skips re-renders when the widget JSON is unchanged.
const WidgetRendererInner: React.FC<{ raw: string }> = memo(({ raw }) => {
  const createNewArtifact = useKotobaStore((s) => s.createNewArtifact);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const [sortCol, setSortCol] = useState<number | null>(null);
  const [sortAsc, setSortAsc] = useState(true);
  const plotRef = useRef<HTMLDivElement | null>(null);

  const spec = useMemo<WidgetSpec | null>(() => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return null;
    }
    if (!isPlainRecord(parsed)) return null;

    if (parsed.type === "table") {
      // Structural checks first: missing/wrong-typed columns|rows is the
      // classic partial-LLM-JSON failure and must not reach `.map`/`.length`.
      if (!Array.isArray(parsed.columns) || !Array.isArray(parsed.rows)) return null;
      if (parsed.columns.length === 0) return null;
      if (
        !parsed.columns.every(
          (c) => typeof c === "string" || typeof c === "number" || typeof c === "boolean",
        )
      ) {
        return null;
      }
      if (!parsed.rows.every((r) => Array.isArray(r) && r.every(isSafeCell))) return null;
      return {
        type: "table",
        title: typeof parsed.title === "string" ? parsed.title : undefined,
        columns: parsed.columns.map((c) => String(c)),
        rows: parsed.rows.map((r) => (r as unknown[]).map(normalizeCell)),
      };
    }

    if (parsed.type === "chart") {
      if (!Array.isArray(parsed.data) || parsed.data.length === 0) return null;
      if (typeof parsed.xKey !== "string" || parsed.xKey.length === 0) return null;
      if (parsed.series !== undefined && !Array.isArray(parsed.series)) return null;
      if (
        Array.isArray(parsed.series) &&
        !parsed.series.every(
          (s) =>
            isPlainRecord(s) &&
            typeof s.key === "string" &&
            s.key.length > 0 &&
            (s.label === undefined || typeof s.label === "string") &&
            (s.color === undefined || typeof s.color === "string"),
        )
      ) {
        return null;
      }
      if (
        !parsed.data.every(
          (d) =>
            isPlainRecord(d) &&
            Object.values(d).every(
              (v) => isSafeCell(v) && (typeof v !== "number" || Number.isFinite(v)),
            ),
        )
      ) {
        return null;
      }
      const chartType: ChartWidgetSpec["chartType"] =
        parsed.chartType === "line" || parsed.chartType === "area" || parsed.chartType === "pie"
          ? parsed.chartType
          : "bar";
      return {
        type: "chart",
        chartType,
        title: typeof parsed.title === "string" ? parsed.title : undefined,
        xKey: parsed.xKey,
        series: Array.isArray(parsed.series)
          ? parsed.series.map((s) => {
              const rec = s as UnknownRecord;
              return {
                key: rec.key as string,
                label: rec.label as string | undefined,
                color: rec.color as string | undefined,
              };
            })
          : [],
        data: parsed.data.map((d) => {
          const rec = d as UnknownRecord;
          const out: Record<string, string | number> = {};
          for (const [k, v] of Object.entries(rec)) out[k] = normalizeCell(v);
          return out;
        }),
      };
    }

    return null;
  }, [raw]);

  /* Only fetch the chart vendor when the plot box is close to the viewport.
     Off-screen widgets in a long transcript therefore cost nothing until the
     reader scrolls toward them. */
  const chartOnScreen = useOnScreen(plotRef);

  if (!spec) {
    // Malformed/incomplete JSON (including a still-streaming partial payload):
    // never throw or spin forever -- show the source in a notice card.
    return <InvalidWidgetCard raw={raw} message="incomplete or malformed widget data" />;
  }

  const openDataInSheets = async (title: string, headers: string[], dataRows: string[][]) => {
    await createNewArtifact({
      conversation_id: activeConversationId,
      kind: "sheet",
      title,
      content_json: JSON.stringify({
        sheets: [{ name: "Data", rows: [headers, ...dataRows] }],
      }),
    });
  };

  if (spec.type === "chart") {
    const chartType = spec.chartType ?? "bar";
    // Validation already guarantees these shapes; re-check defensively so no
    // downstream `.map` can throw on an exotic payload.
    const validSeries = (Array.isArray(spec.series) ? spec.series : []).filter(
      (s) => isPlainRecord(s) && typeof s.key === "string" && s.key.length > 0,
    );
    const series: ChartSeries[] = validSeries.length
      ? validSeries.map((s) => ({
          key: s.key,
          label: typeof s.label === "string" && s.label ? s.label : undefined,
          color: typeof s.color === "string" && s.color ? s.color : undefined,
        }))
      : [{ key: "value", label: "Value" }];
    const safeData = Array.isArray(spec.data) ? spec.data : [];
    const safeXKey = typeof spec.xKey === "string" && spec.xKey ? spec.xKey : "value";

    const handleOpenInSheets = () => {
      const headers = [safeXKey, ...series.map((s) => s.label || s.key)];
      const rows = safeData.map((d) => {
        const datum = isPlainRecord(d) ? d : {};
        return [
          String(datum[safeXKey] ?? ""),
          ...series.map((s) => String(datum[s.key] ?? "")),
        ];
      });
      void openDataInSheets(spec.title || "Chart Data", headers, rows);
    };

    return (
      <div
        data-testid="kotoba-widget-chart"
        className="my-[16px] overflow-hidden rounded-[10px]"
        style={FRAME_STYLE}
      >
        <div
          className="flex items-center justify-between gap-[8px] py-[8px] pl-[12px] pr-[8px]"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <div className="flex min-w-0 items-center gap-[8px]">
            <span
              className="h-[2px] w-[12px] shrink-0 rounded-full"
              style={{ backgroundColor: "var(--studio-sheet)" }}
              aria-hidden="true"
            />
            <BarChart3 className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <span
              className="truncate text-[13px] leading-[18px] font-semibold tracking-[-0.005em]"
              style={{ color: "var(--ink)" }}
            >
              {spec.title || "Interactive Chart"}
            </span>
            <span
              className="font-mono-code shrink-0 text-[10px] leading-[14px] uppercase tracking-[0.09em]"
              style={{ color: "var(--muted)" }}
            >
              {chartType}
            </span>
          </div>
          <button
            type="button"
            onClick={handleOpenInSheets}
            className="kt-btn-secondary flex h-[26px] shrink-0 items-center gap-[5px] px-[7px] text-[11.5px] leading-[16px] font-medium"
            style={{ border: "1px solid var(--border)" }}
          >
            <Table2 className="h-[13px] w-[13px]" strokeWidth={1.75} style={{ color: "var(--studio-sheet)" }} aria-hidden="true" />
            <span>Open in Sheets</span>
          </button>
        </div>

        <div className={PLOT_BOX_CLASS} ref={plotRef}>
          {chartOnScreen ? (
            <Suspense fallback={<ChartPending label="loading chart" />}>
              <ChunkBoundary fallback={<ChartPending label="chart unavailable" />}>
                <ChartBody spec={spec} />
              </ChunkBoundary>
            </Suspense>
          ) : (
            <ChartPending label={spec.title || "chart"} />
          )}
        </div>
      </div>
    );
  }

  // Validation already guarantees array shapes; re-check defensively.
  const safeColumns: string[] = (Array.isArray(spec.columns) ? spec.columns : []).map((c) =>
    String(c ?? ""),
  );
  const safeRows: (string | number)[][] = (Array.isArray(spec.rows) ? spec.rows : []).map((r) =>
    Array.isArray(r) ? r.map(normalizeCell) : [],
  );
  const sortedRows = [...safeRows];
  if (sortCol !== null) {
    sortedRows.sort((a, b) => {
      const av = (Array.isArray(a) ? a[sortCol] : undefined) ?? "";
      const bv = (Array.isArray(b) ? b[sortCol] : undefined) ?? "";
      const an = Number(av);
      const bn = Number(bv);
      const cmp =
        !Number.isNaN(an) && !Number.isNaN(bn)
          ? an - bn
          : String(av).localeCompare(String(bv));
      return sortAsc ? cmp : -cmp;
    });
  }

  return (
    <div
      data-testid="kotoba-widget-table"
      className="my-[16px] overflow-hidden rounded-[10px]"
      style={FRAME_STYLE}
    >
      <div
        className="flex items-center justify-between gap-[8px] py-[8px] pl-[12px] pr-[8px]"
        style={{ borderBottom: "1px solid var(--border)" }}
      >
        <span className="flex min-w-0 items-center gap-[8px]">
          <span
            className="h-[2px] w-[12px] shrink-0 rounded-full"
            style={{ backgroundColor: "var(--studio-sheet)" }}
            aria-hidden="true"
          />
          <Table2 className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
          <span
            className="truncate text-[13px] leading-[18px] font-semibold tracking-[-0.005em]"
            style={{ color: "var(--ink)" }}
          >
            {spec.title || "Data Table"}
          </span>
          <span
            className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px] uppercase tracking-[0.09em]"
            style={{ color: "var(--muted)" }}
          >
            {safeRows.length}×{safeColumns.length}
          </span>
        </span>
        <button
          type="button"
          onClick={() =>
            void openDataInSheets(
              spec.title || "Table Data",
              safeColumns,
              safeRows.map((r) => r.map(String)),
            )
          }
          className="kt-btn-secondary flex h-[26px] shrink-0 items-center gap-[5px] px-[7px] text-[11.5px] leading-[16px] font-medium"
          style={{ border: "1px solid var(--border)" }}
        >
          <Table2 className="h-[13px] w-[13px]" strokeWidth={1.75} style={{ color: "var(--studio-sheet)" }} aria-hidden="true" />
          <span>Open in Sheets</span>
        </button>
      </div>
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-[13px] leading-[18px]">
          <thead>
            <tr style={{ backgroundColor: "var(--surface-2)" }}>
              {safeColumns.map((col, idx) => {
                const isSorted = sortCol === idx;
                return (
                  <th
                    key={`${col}-${idx}`}
                    className="h-[34px] px-[11px] text-left text-[11px] leading-[16px] font-semibold"
                    style={{
                      borderBottom: "1px solid var(--border-strong)",
                      color: isSorted ? "var(--ink)" : "var(--ink-secondary)",
                    }}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        if (sortCol === idx) setSortAsc((a) => !a);
                        else {
                          setSortCol(idx);
                          setSortAsc(true);
                        }
                      }}
                      aria-label={`Sort by ${col}${isSorted ? (sortAsc ? ", ascending" : ", descending") : ""}`}
                      className="font-mono-code flex h-[28px] items-center gap-[4px] text-left text-[10.5px] uppercase tracking-[0.05em] transition-colors hover:text-[var(--ink)]"
                      style={{ color: isSorted ? "var(--accent)" : "var(--ink-secondary)" }}
                    >
                      <span className="truncate">{col}</span>
                      {isSorted ? (
                        sortAsc ? (
                          <ArrowUp className="h-[11px] w-[11px] shrink-0" strokeWidth={2} />
                        ) : (
                          <ArrowDown className="h-[11px] w-[11px] shrink-0" strokeWidth={2} />
                        )
                      ) : (
                        <ArrowUpDown className="h-[11px] w-[11px] shrink-0 opacity-45" strokeWidth={1.75} />
                      )}
                    </button>
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {sortedRows.map((row, rIdx) => (
              <tr
                key={rIdx}
                className="kt-transition h-[32px] hover:bg-[var(--surface-2)]"
              >
                {row.map((cell, cIdx) => {
                  const str = String(cell);
                  const isNum = str !== "" && !Number.isNaN(Number(str));
                  return (
                    <td
                      key={cIdx}
                      className={`h-[32px] px-[11px] ${
                        isNum ? "font-mono-code tabular-nums text-right" : "text-left"
                      }`}
                      style={{
                        borderBottom: "1px solid var(--border)",
                        color: isNum ? "var(--ink)" : "var(--ink-secondary)",
                      }}
                    >
                      {str}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
});

/** Public widget entry point: validated inner render inside a local error
 *  boundary, so one bad widget degrades to a notice card and never crashes
 *  the surrounding chat thread. */
export const WidgetRenderer: React.FC<{ raw: string }> = memo(({ raw }) => (
  <WidgetErrorBoundary raw={raw}>
    <WidgetRendererInner raw={raw} />
  </WidgetErrorBoundary>
));

/* Mermaid cards are usually several screens tall once rendered, and every one
   in the transcript would otherwise start its own render pass on mount. The
   wrapper stays in the tree so the transcript's scroll height is unchanged;
   only the work waits. */
export const MermaidBlock: React.FC<{ code: string }> = memo(({ code }) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const onScreen = useOnScreen(hostRef);

  return (
    <div ref={hostRef} data-testid="kotoba-mermaid-host" data-mounted={onScreen ? "true" : "false"}>
      {onScreen ? (
        <Suspense fallback={<MermaidSourceCard code={code} failed={false} waiting={false} />}>
          <ChunkBoundary fallback={<MermaidSourceCard code={code} failed waiting={false} />}>
            <MermaidBody code={code} />
          </ChunkBoundary>
        </Suspense>
      ) : (
        <MermaidSourceCard code={code} failed={false} waiting />
      )}
    </div>
  );
});
