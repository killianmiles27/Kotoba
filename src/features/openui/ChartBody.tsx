import React from "react";
import {
  ResponsiveContainer,
  BarChart,
  Bar,
  LineChart,
  Line,
  AreaChart,
  Area,
  PieChart,
  Pie,
  Cell,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  Legend,
} from "recharts";
import type { TooltipContentProps, TooltipValueType } from "recharts";

/* Chart body of the OpenUI widget. This module is reached only through the
   `React.lazy` import in WidgetRenderer, so Recharts plus its d3 dependencies
   stay out of the chat chunk until a chart widget actually renders. */

export interface ChartSeries {
  key: string;
  label?: string;
  color?: string;
}

export interface ChartWidgetSpec {
  type: "chart";
  chartType?: "bar" | "line" | "area" | "pie";
  title?: string;
  xKey: string;
  series: ChartSeries[];
  data: Record<string, string | number>[];
}

/* Desaturated planetary studio accents — docs, sheets, slides, design, whiteboard.
   Order matters: the first series always reads as "docs" periwinkle. */
const STUDIO_CHART_COLORS = [
  "var(--studio-doc)",
  "var(--studio-sheet)",
  "var(--studio-slides)",
  "var(--studio-design)",
  "var(--studio-whiteboard)",
];

const AXIS_TICK = { fontSize: 11, fontFamily: "var(--font-mono)", fill: "var(--muted)" };

const GRID_STROKE = "var(--canvas-grid)";

const LEGEND_STYLE: React.CSSProperties = {
  fontSize: 11,
  fontFamily: "var(--font-mono)",
  color: "var(--ink-secondary)",
  paddingTop: 8,
};

const CURSOR_STYLE = {
  fill: "var(--surface-2)",
  stroke: "var(--border-strong)",
  strokeDasharray: "3 3",
};

function seriesColor(series: ChartSeries, index: number): string {
  return series.color || STUDIO_CHART_COLORS[index % STUDIO_CHART_COLORS.length];
}

function formatValue(value: TooltipValueType | undefined): string {
  if (value === undefined || value === null) return "—";
  if (typeof value === "number") {
    return Number.isInteger(value) ? value.toLocaleString() : value.toLocaleString(undefined, { maximumFractionDigits: 2 });
  }
  if (Array.isArray(value)) return value.join(" – ");
  const numeric = Number(value);
  if (value !== "" && !Number.isNaN(numeric)) {
    return Number.isInteger(numeric)
      ? numeric.toLocaleString()
      : numeric.toLocaleString(undefined, { maximumFractionDigits: 2 });
  }
  return String(value);
}

/** Crisp obsidian tooltip — hairline rim, mono tabular figures, series swatches. */
const StudioTooltip: React.FC<TooltipContentProps<TooltipValueType, string | number>> = ({
  active,
  payload,
  label,
}) => {
  if (!active || !payload || payload.length === 0) return null;
  return (
    <div
      className="overflow-hidden rounded-[7px]"
      style={{
        backgroundColor: "var(--surface-solid)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-floating)",
        minWidth: 132,
      }}
    >
      {label !== undefined && label !== null && label !== "" && (
        <div
          className="font-mono-code truncate px-[10px] py-[6px] text-[10.5px] leading-[14px] uppercase tracking-[0.07em]"
          style={{
            color: "var(--ink-secondary)",
            backgroundColor: "var(--surface-2)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          {String(label)}
        </div>
      )}
      <div className="flex flex-col gap-[5px] px-[10px] py-[7px]">
        {payload.map((entry, index) => (
          <div key={`${String(entry.dataKey ?? entry.name ?? index)}`} className="flex items-center justify-between gap-[14px]">
            <span className="flex min-w-0 items-center gap-[6px]">
              <span
                className="h-[7px] w-[7px] shrink-0 rounded-[1.5px]"
                style={{
                  backgroundColor: entry.color || entry.payload?.fill || "var(--accent)",
                }}
                aria-hidden="true"
              />
              <span
                className="truncate text-[11.5px] leading-[16px]"
                style={{ color: "var(--ink-secondary)" }}
              >
                {String(entry.name ?? entry.dataKey ?? "")}
              </span>
            </span>
            <span
              className="font-mono-code tabular-nums shrink-0 text-[11.5px] leading-[16px] font-medium"
              style={{ color: "var(--ink)" }}
            >
              {formatValue(entry.value)}
            </span>
          </div>
        ))}
      </div>
    </div>
  );
};

const renderStudioTooltip = (props: TooltipContentProps<TooltipValueType, string | number>) => (
  <StudioTooltip {...props} />
);

const tooltipProps = {
  content: renderStudioTooltip,
  cursor: CURSOR_STYLE,
  wrapperStyle: { outline: "none", zIndex: 30 },
} as const;

/** Rendered inside the widget's fixed 240px plot box, so `initialDimension`
    lets Recharts draw on the first frame instead of one blank resize tick. */
export const ChartBody: React.FC<{ spec: ChartWidgetSpec }> = ({ spec }) => {
  const chartType = spec.chartType ?? "bar";
  const series = spec.series?.length
    ? spec.series
    : [{ key: "value", label: "Value", color: STUDIO_CHART_COLORS[0] }];

  const margin = { top: 10, right: 14, left: -10, bottom: 2 };

  return (
    <ResponsiveContainer
      width="100%"
      height="100%"
      initialDimension={{ width: 560, height: 220 }}
      debounce={0}
    >
      {chartType === "line" ? (
        <LineChart data={spec.data} margin={margin}>
          <CartesianGrid strokeDasharray="2 4" stroke={GRID_STROKE} vertical={false} />
          <XAxis
            dataKey={spec.xKey}
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={{ stroke: "var(--border)" }}
          />
          <YAxis
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={false}
            width={44}
          />
          <Tooltip {...tooltipProps} />
          <Legend wrapperStyle={LEGEND_STYLE} iconType="plainline" iconSize={14} />
          {series.map((s, idx) => {
            const col = seriesColor(s, idx);
            return (
              <Line
                key={s.key}
                type="monotone"
                dataKey={s.key}
                name={s.label || s.key}
                stroke={col}
                strokeWidth={2}
                dot={{ r: 2.5, strokeWidth: 0, fill: col }}
                activeDot={{ r: 4, strokeWidth: 2, stroke: "var(--surface-solid)", fill: col }}
                animationDuration={520}
              />
            );
          })}
        </LineChart>
      ) : chartType === "area" ? (
        <AreaChart data={spec.data} margin={margin}>
          <defs>
            {series.map((s, idx) => {
              const id = `apsis-area-${idx}`;
              const col = seriesColor(s, idx);
              return (
                <linearGradient key={id} id={id} x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0%" stopColor={col} stopOpacity={0.3} />
                  <stop offset="100%" stopColor={col} stopOpacity={0.02} />
                </linearGradient>
              );
            })}
          </defs>
          <CartesianGrid strokeDasharray="2 4" stroke={GRID_STROKE} vertical={false} />
          <XAxis
            dataKey={spec.xKey}
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={{ stroke: "var(--border)" }}
          />
          <YAxis
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={false}
            width={44}
          />
          <Tooltip {...tooltipProps} />
          <Legend wrapperStyle={LEGEND_STYLE} iconType="square" iconSize={8} />
          {series.map((s, idx) => {
            const col = seriesColor(s, idx);
            return (
              <Area
                key={s.key}
                type="monotone"
                dataKey={s.key}
                name={s.label || s.key}
                stroke={col}
                strokeWidth={2}
                fill={`url(#apsis-area-${idx})`}
                activeDot={{ r: 4, strokeWidth: 2, stroke: "var(--surface-solid)", fill: col }}
                animationDuration={520}
              />
            );
          })}
        </AreaChart>
      ) : chartType === "pie" ? (
        <PieChart margin={{ top: 4, right: 4, left: 4, bottom: 4 }}>
          <Tooltip {...tooltipProps} cursor={false} />
          <Legend wrapperStyle={LEGEND_STYLE} iconType="circle" iconSize={8} />
          <Pie
            data={spec.data}
            dataKey={series[0].key}
            nameKey={spec.xKey}
            cx="50%"
            cy="46%"
            innerRadius={44}
            outerRadius={78}
            paddingAngle={2}
            stroke="var(--surface-solid)"
            strokeWidth={2}
            labelLine={{ stroke: "var(--border-strong)", strokeWidth: 1 }}
            label={(props) => {
              const percent = props.percent ?? 0;
              if (percent <= 0.055 || !props.x || !props.y) return <g />;
              return (
                <text
                  x={props.x}
                  y={props.y}
                  fill="var(--ink-secondary)"
                  textAnchor={props.textAnchor ?? "middle"}
                  dominantBaseline="central"
                  style={{
                    fontFamily: "var(--font-mono)",
                    fontSize: 10.5,
                    fontVariantNumeric: "tabular-nums",
                  }}
                >
                  {`${Math.round(percent * 100)}%`}
                </text>
              );
            }}
            animationDuration={520}
          >
            {spec.data.map((_, idx) => (
              <Cell
                key={idx}
                fill={STUDIO_CHART_COLORS[idx % STUDIO_CHART_COLORS.length]}
                stroke="var(--surface-solid)"
              />
            ))}
          </Pie>
        </PieChart>
      ) : (
        <BarChart data={spec.data} margin={margin} barCategoryGap="22%">
          <CartesianGrid strokeDasharray="2 4" stroke={GRID_STROKE} vertical={false} />
          <XAxis
            dataKey={spec.xKey}
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={{ stroke: "var(--border)" }}
          />
          <YAxis
            stroke="var(--border-strong)"
            tick={AXIS_TICK}
            tickLine={false}
            axisLine={false}
            width={44}
          />
          <Tooltip {...tooltipProps} />
          <Legend wrapperStyle={LEGEND_STYLE} iconType="square" iconSize={8} />
          {series.map((s, idx) => (
            <Bar
              key={s.key}
              dataKey={s.key}
              name={s.label || s.key}
              fill={seriesColor(s, idx)}
              radius={[3, 3, 0, 0]}
              maxBarSize={44}
              animationDuration={520}
            />
          ))}
        </BarChart>
      )}
    </ResponsiveContainer>
  );
};
