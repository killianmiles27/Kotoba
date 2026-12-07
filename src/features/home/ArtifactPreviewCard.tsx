import React, { useMemo } from "react";
import {
  FileText,
  Presentation,
  Table2,
  Palette,
  PenTool,
} from "lucide-react";
import type { Artifact } from "../../lib/types";

function relativeTime(iso: string): string {
  const diffMs = Date.now() - new Date(iso).getTime();
  if (!Number.isFinite(diffMs) || diffMs < 60_000) return "just now";
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}

function absoluteDate(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function stripHtml(html: string): string {
  return html
    .replace(/<style[^>]*>[\s\S]*?<\/style>/gi, " ")
    .replace(/<script[^>]*>[\s\S]*?<\/script>/gi, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/&nbsp;/g, " ")
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/\s+/g, " ")
    .trim();
}

interface ParsedPreview {
  summary: string;
  meta?: string;
  tableRows?: string[][];
}

/**
 * Preview parsing is capped: a large doc/sheet can be hundreds of KB of JSON,
 * and Home renders up to three folios on the critical path of the first paint.
 * A folio shows at most two lines / two table rows, so only the head of the
 * payload can ever be visible.
 */
const PREVIEW_CHAR_LIMIT = 4096;

/**
 * Parse the head of an artifact's JSON. When the payload is longer than the
 * cap we still try the capped slice first, and fall back to the raw slice as
 * plain text — a folio must never stall the desk, and must never throw.
 */
function extractPreview(artifact: Artifact): ParsedPreview {
  const raw = artifact.content_json?.trim();
  if (!raw) {
    return { summary: "Blank canvas — click to open and start editing." };
  }
  // Cap the payload: a large doc/sheet is mostly invisible to a two-line folio,
  // and parsing all of it on the Home paint path is the stall we are removing.
  const capped = raw.length > PREVIEW_CHAR_LIMIT ? raw.slice(0, PREVIEW_CHAR_LIMIT) : raw;
  return parsePreviewJson(capped, artifact.kind);
}

function parsePreviewJson(raw: string, kind: string): ParsedPreview {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;

    if (kind === "doc") {
      const html =
        typeof parsed.html === "string"
          ? parsed.html
          : typeof parsed.content === "string"
            ? parsed.content
            : "";
      const plain = stripHtml(html);
      const words = plain ? plain.split(/\s+/).length : 0;
      return {
        summary: plain || "Empty document — click to begin drafting.",
        meta: words > 0 ? `${words} words` : undefined,
      };
    }

    if (kind === "slides") {
      const slides = Array.isArray(parsed.slides) ? parsed.slides : [];
      const first = slides[0] as Record<string, unknown> | undefined;
      const firstTitle =
        typeof first?.title === "string" && first.title.trim()
          ? first.title.trim()
          : typeof first?.heading === "string"
            ? first.heading.trim()
            : "";
      const firstBody =
        typeof first?.subtitle === "string"
          ? first.subtitle.trim()
          : typeof first?.body === "string"
            ? stripHtml(first.body)
            : "";
      return {
        summary:
          [firstTitle, firstBody].filter(Boolean).join(" — ") ||
          "16:9 presentation deck ready to edit.",
        meta: slides.length > 0 ? `${slides.length} slide${slides.length === 1 ? "" : "s"}` : "Deck",
      };
    }

    if (kind === "sheet") {
      const sheets = Array.isArray(parsed.sheets) ? parsed.sheets : [];
      const firstSheet = sheets[0] as Record<string, unknown> | undefined;
      const cells = (firstSheet?.cells ?? parsed.cells) as Record<string, unknown> | undefined;
      if (cells && typeof cells === "object") {
        const rows: string[][] = [];
        for (let r = 1; r <= 3; r++) {
          const rowVals = ["A", "B", "C"].map((col) => {
            const val = cells[`${col}${r}`];
            if (typeof val === "string") return val;
            if (val && typeof val === "object" && "raw" in (val as Record<string, unknown>)) {
              return String((val as Record<string, unknown>).raw ?? "");
            }
            return "";
          });
          if (rowVals.some((v) => v.trim().length > 0)) {
            rows.push(rowVals);
          }
        }
        if (rows.length > 0) {
          return {
            summary: "",
            meta: `${Object.keys(cells).length} cells`,
            tableRows: rows,
          };
        }
      }
      return { summary: "Spreadsheet grid with live formulas.", meta: "Sheet" };
    }

    if (kind === "design") {
      const elements = Array.isArray(parsed.elements) ? parsed.elements : [];
      const subtitle =
        typeof parsed.subtitle === "string" && parsed.subtitle.trim()
          ? parsed.subtitle.trim()
          : elements.length > 0
            ? `${elements.length} artboard layers ready to edit.`
            : "Visual artboard for infographics and layouts.";
      return { summary: subtitle, meta: "Artboard" };
    }

    if (kind === "whiteboard") {
      const elements = Array.isArray(parsed.elements) ? parsed.elements : [];
      return {
        summary:
          elements.length > 0
            ? `${elements.length} diagram elements on infinite canvas.`
            : "Freeform whiteboard canvas for flows and diagrams.",
        meta: "Canvas",
      };
    }

    return { summary: "Open in studio to inspect and edit." };
  } catch {
    const plain = stripHtml(raw);
    return { summary: plain || "Open in studio to inspect and edit." };
  }
}

function kindMeta(kind: string): {
  tintBg: string;
  accent: string;
  label: string;
  icon: React.ReactNode;
} {
  switch (kind) {
    case "doc":
      return {
        tintBg: "var(--preview-doc)",
        accent: "var(--studio-doc)",
        label: "Doc",
        icon: <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
    case "slides":
      return {
        tintBg: "var(--preview-slides)",
        accent: "var(--studio-slides)",
        label: "Slides",
        icon: <Presentation className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
    case "sheet":
      return {
        tintBg: "var(--preview-sheet)",
        accent: "var(--studio-sheet)",
        label: "Sheet",
        icon: <Table2 className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
    case "design":
      return {
        tintBg: "var(--preview-design)",
        accent: "var(--studio-design)",
        label: "Design",
        icon: <Palette className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
    case "whiteboard":
      return {
        tintBg: "var(--preview-whiteboard)",
        accent: "var(--studio-whiteboard)",
        label: "Whiteboard",
        icon: <PenTool className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
    default:
      return {
        tintBg: "var(--preview-doc)",
        accent: "var(--muted)",
        label: "Artifact",
        icon: <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} />,
      };
  }
}

interface ArtifactPreviewCardProps {
  artifact: Artifact;
  onOpen: (id: string) => void;
}

/**
 * Real-Content Artifact Folio:
 * Shows actual document prose, slide summary, or spreadsheet rows on a crisp sheet
 * resting on the desk — no fake wireframe lines or decorative corner marks.
 */
export const ArtifactPreviewCard: React.FC<ArtifactPreviewCardProps> = ({
  artifact,
  onOpen,
}) => {
  const { tintBg, accent, label, icon } = kindMeta(artifact.kind);
  const absDate = absoluteDate(artifact.updated_at);
  // Keyed on the three fields that can change the preview: the folio for an
  // untouched artifact never re-parses while the desk re-renders.
  const preview = useMemo(
    () => extractPreview(artifact),
    [artifact.id, artifact.updated_at, artifact.content_json],
  );

  return (
    <button
      type="button"
      onClick={() => onOpen(artifact.id)}
      data-testid={`artifact-card-${artifact.kind}`}
      title={`${artifact.title} — ${label} · Updated ${absDate}`}
      aria-label={`${artifact.title}, ${label}, updated ${absDate}`}
      className="kt-artifact-card flex h-[144px] w-full flex-col justify-between overflow-hidden p-[14px] text-left"
    >
      {/* Top row: studio icon badge + label + timestamp */}
      <div className="flex w-full items-center justify-between gap-[8px]">
        <span className="inline-flex items-center gap-[6px]">
          <span
            className="flex h-[22px] w-[22px] items-center justify-center rounded-[6px]"
            style={{ backgroundColor: tintBg, color: accent }}
            aria-hidden="true"
          >
            {icon}
          </span>
          <span
            className="text-[12px] leading-[16px] font-medium"
            style={{ color: accent }}
          >
            {label}
          </span>
        </span>
        <span
          className="tabular-nums shrink-0 text-[11px] leading-[16px]"
          style={{ color: "var(--muted)" }}
        >
          {relativeTime(artifact.updated_at)}
        </span>
      </div>

      {/* Title */}
      <div
        className="mt-[8px] truncate text-[14px] leading-[20px] font-semibold tracking-[-0.01em]"
        style={{ color: "var(--ink)" }}
      >
        {artifact.title}
      </div>

      {/* Real-content excerpt or compact sheet preview */}
      <div className="mt-[4px] min-h-0 flex-1 overflow-hidden">
        {preview.tableRows ? (
          <div
            className="font-mono-code tabular-nums grid grid-cols-3 gap-x-[6px] gap-y-[2px] text-[11px] leading-[16px]"
            style={{ color: "var(--ink-secondary)" }}
          >
            {preview.tableRows.slice(0, 2).map((row, rIdx) =>
              row.map((cell, cIdx) => (
                <span
                  key={`${rIdx}-${cIdx}`}
                  className={`truncate ${rIdx === 0 ? "font-medium" : ""}`}
                  style={{ color: rIdx === 0 ? "var(--ink)" : "var(--muted)" }}
                >
                  {cell || "—"}
                </span>
              )),
            )}
          </div>
        ) : (
          <p
            className="line-clamp-2 text-[12px] leading-[17px]"
            style={{ color: "var(--muted)" }}
          >
            {preview.summary}
          </p>
        )}
      </div>
    </button>
  );
};
