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
export const WidgetRenderer: React.FC<{ raw: string }> = memo(({ raw }) => {
  const createNewArtifact = useKotobaStore((s) => s.createNewArtifact);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const [sortCol, setSortCol] = useState<number | null>(null);
  const [sortAsc, setSortAsc] = useState(true);
  const plotRef = useRef<HTMLDivElement | null>(null);

  const spec = useMemo<WidgetSpec | null>(() => {
    try {
      const parsed = JSON.parse(raw) as WidgetSpec;
      if (parsed && (parsed.type === "chart" || parsed.type === "table")) {
        return parsed;
      }
      return null;
    } catch {
      return null;
    }
  }, [raw]);

  /* Only fetch the chart vendor when the plot box is close to the viewport.
     Off-screen widgets in a long transcript therefore cost nothing until the
     reader scrolls toward them. */
  const chartOnScreen = useOnScreen(plotRef);

  if (!spec) {
    return (
      <div
        className="my-[12px] flex items-center gap-[8px] rounded-[8px] px-[12px] py-[10px] text-[12px] leading-[16px]"
        style={{
          backgroundColor: "var(--surface)",
          border: "1px solid var(--border)",
          color: "var(--muted)",
        }}
      >
        <BarChart3 className="h-4 w-4 shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
        <span>Preparing interactive widget…</span>
      </div>
    );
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
    const series: ChartSeries[] = spec.series?.length ? spec.series : [{ key: "value", label: "Value" }];

    const handleOpenInSheets = () => {
      const headers = [spec.xKey, ...series.map((s) => s.label || s.key)];
      const rows = spec.data.map((d) => [
        String(d[spec.xKey] ?? ""),
        ...series.map((s) => String(d[s.key] ?? "")),
      ]);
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

  const sortedRows = [...spec.rows];
  if (sortCol !== null) {
    sortedRows.sort((a, b) => {
      const av = a[sortCol] ?? "";
      const bv = b[sortCol] ?? "";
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
            {spec.rows.length}×{spec.columns.length}
          </span>
        </span>
        <button
          type="button"
          onClick={() =>
            void openDataInSheets(
              spec.title || "Table Data",
              spec.columns,
              spec.rows.map((r) => r.map(String)),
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
              {spec.columns.map((col, idx) => {
                const isSorted = sortCol === idx;
                return (
                  <th
                    key={col}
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
