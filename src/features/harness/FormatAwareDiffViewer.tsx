import React, { useId, useState } from "react";
import {
  AlignLeft,
  AlertTriangle,
  Check,
  Columns2,
  Copy,
  FileText,
  FileType,
  GitCompareArrows,
  Lock,
  MessageSquare,
  Presentation,
  ScanLine,
  ShieldAlert,
  ShieldCheck,
  Table2,
} from "lucide-react";
import { HashChip, SectionHeader, StatusPill } from "./harnessUi";

type FormatKey = "docx" | "xlsx" | "pptx" | "pdf";
type GateStatus = "Clean" | "Quarantined";
/**
 * Review is not wired to a staged-revision IPC command, so the viewer never
 * leaves "awaiting": the Approve / Request Changes controls stay disabled.
 */
type ReviewState = "awaiting";

export interface FormatAwareDiffViewerProps {
  /** Opens a specific format tab on mount. Defaults to DOCX Redline. */
  initialFormat?: FormatKey;
  className?: string;
}

interface FormatMeta {
  key: FormatKey;
  label: string;
  extension: string;
  fileName: string;
  size: string;
  originalHash: string;
  stagedHash: string;
  ingested: string;
  Icon: React.ComponentType<{ size?: number; strokeWidth?: number }>;
}

interface GateItem {
  label: string;
  status: GateStatus;
  detail: string;
}

interface TrackSegment {
  kind: "same" | "ins" | "del";
  text: string;
  author?: string;
  timestamp?: string;
}

interface DocBlock {
  id: string;
  section: string;
  segments: TrackSegment[];
  comment?: {
    author: string;
    timestamp: string;
    quote: string;
    body: string;
  };
}

interface CellChange {
  cell: string;
  previousFormula: string;
  newFormula: string;
  previousValue: string;
  newValue: string;
  delta: string;
  impact: string;
  errorScan: string;
}

interface SlideChange {
  kind: "added" | "removed" | "changed";
  text: string;
}

interface SlideDiff {
  number: string;
  title: string;
  status: "Unchanged" | "Revised" | "Needs attention";
  changes: SlideChange[];
  scrollHeight: number;
  pixelDelta: string;
  note: string;
  smartArt?: boolean;
}

interface RedactionCheck {
  label: string;
  result: "PASS" | "VERIFIED";
  detail: string;
}

const FORMATS: FormatMeta[] = [
  {
    key: "docx",
    label: "DOCX Redline",
    extension: "DOCX",
    fileName: "Q3 Board Briefing.docx",
    size: "148 KB",
    originalHash: "c561f42327e8b79eec55980f908b97c07f86176bf1b424cb711b66ac80ae3fbb",
    stagedHash: "89dd3728109e63a185ede79a7fbf8113ae0406ffe465e6492fd4564e8d301596",
    ingested: "2026-03-04T09:38:11Z",
    Icon: FileText,
  },
  {
    key: "xlsx",
    label: "XLSX Formulas",
    extension: "XLSX",
    fileName: "Q3 Financial Model.xlsx",
    size: "312 KB",
    originalHash: "337ab7332c563bf314af383da15851d4d7f0bfe6cb472707f699498d4487243f",
    stagedHash: "2e42c95b80c86731d4faecf32e23b3e11ae66124719640fc116132515cf29e8a",
    ingested: "2026-03-04T10:04:26Z",
    Icon: Table2,
  },
  {
    key: "pptx",
    label: "PPTX Slides",
    extension: "PPTX",
    fileName: "Q3 Board Deck.pptx",
    size: "2.4 MB",
    originalHash: "c60a657f46fc78e6bee3e767a605d24eb9872ec6aea4f67d49d4ae10b906fe0f",
    stagedHash: "d12b243e8f356cef07d5afaf89c8721ac07b23b07fa015c0b71a15932239a886",
    ingested: "2026-03-04T10:19:03Z",
    Icon: Presentation,
  },
  {
    key: "pdf",
    label: "PDF Redaction",
    extension: "PDF",
    fileName: "Q3 Briefing Redacted.pdf",
    size: "896 KB",
    originalHash: "fc98a33f865c1bea7aa46a6ca994becd99e74171994063ec6522a9ad14f0895e",
    stagedHash: "b322056a038927a2a467fc484915fbc5586d8e0a932fb8f39ccc579bc6076ce2",
    ingested: "2026-03-04T10:31:47Z",
    Icon: FileType,
  },
];

const GATE_ITEMS: GateItem[] = [
  { label: "Macros", status: "Clean", detail: "No VBA or .docm payload" },
  { label: "OLE", status: "Clean", detail: "No embedded objects" },
  { label: "External Links", status: "Quarantined", detail: "1 template link blocked before staging" },
  { label: "Archive Bomb", status: "Clean", detail: "Expansion ratio 1.4:1 · 0 unsafe entries" },
];

const TRACK_AUTHOR = "Elena Ruiz";
const INS_TIME = "2026-03-04T09:42:18Z";
const DEL_TIME = "2026-03-04T09:40:52Z";

const DOCX_BLOCKS: DocBlock[] = [
  {
    id: "executive-summary",
    section: "1 · Executive Summary",
    segments: [
      { kind: "same", text: "Revenue for Q3 closed at " },
      { kind: "ins", text: "$18.4M", author: TRACK_AUTHOR, timestamp: INS_TIME },
      { kind: "del", text: "$17.9M", author: TRACK_AUTHOR, timestamp: DEL_TIME },
      { kind: "same", text: ", representing " },
      { kind: "ins", text: "12.6%", author: TRACK_AUTHOR, timestamp: INS_TIME },
      { kind: "del", text: "9.8%", author: TRACK_AUTHOR, timestamp: DEL_TIME },
      { kind: "same", text: " year-over-year growth." },
    ],
    comment: {
      author: "M. Okafor",
      timestamp: "2026-03-04T09:51Z",
      quote: "12.6% year-over-year growth",
      body: "Tie this figure to the audited ledger before board distribution.",
    },
  },
  {
    id: "risk-disclosure",
    section: "2 · Risk Disclosure",
    segments: [
      { kind: "same", text: "The company " },
      { kind: "del", text: "does not expect", author: TRACK_AUTHOR, timestamp: DEL_TIME },
      { kind: "ins", text: "expects", author: TRACK_AUTHOR, timestamp: INS_TIME },
      { kind: "same", text: " any material impact from the pending regulatory review." },
    ],
  },
  {
    id: "footnote",
    section: "3 · Footnote 4",
    segments: [
      { kind: "same", text: "Figures reflect " },
      { kind: "del", text: "unaudited", author: "Priya Shah", timestamp: "2026-03-04T09:35:10Z" },
      { kind: "ins", text: "audited", author: TRACK_AUTHOR, timestamp: INS_TIME },
      { kind: "same", text: " results as of 30 September 2026." },
    ],
  },
];

const XLSX_CHANGES: CellChange[] = [
  {
    cell: "B12",
    previousFormula: '=SUM(B4:B11)',
    newFormula: '=SUMIFS(B4:B11,C4:C11,"EMEA")',
    previousValue: "17,940,000",
    newValue: "18,420,000",
    delta: "+480,000 (+2.68%)",
    impact: "9 downstream · C18, D12, Summary!B7",
    errorScan: "0 errors",
  },
  {
    cell: "C18",
    previousFormula: "=B12/G4",
    newFormula: "=B12/(G4+H4)",
    previousValue: "9.8%",
    newValue: "12.6%",
    delta: "+2.8 pp",
    impact: "4 downstream · KPI!D9, Notes!C4",
    errorScan: "0 errors",
  },
  {
    cell: "D12",
    previousFormula: "=C18*J3",
    newFormula: "=C18*J4",
    previousValue: "2,941,320",
    newValue: "3,349,440",
    delta: "+408,120 (+13.88%)",
    impact: "2 downstream · Summary!B7, Chart!Series2",
    errorScan: "0 errors",
  },
  {
    cell: "F22",
    previousFormula: "=AVERAGE(F4:F21)",
    newFormula: "=AVERAGEIF(C4:C21,\"EMEA\",F4:F21)",
    previousValue: "1,024,600",
    newValue: "1,189,300",
    delta: "+164,700 (+16.08%)",
    impact: "1 downstream · Summary!E9",
    errorScan: "0 errors",
  },
];

const PPTX_SLIDES: SlideDiff[] = [
  {
    number: "01",
    title: "Cover",
    status: "Unchanged",
    changes: [],
    scrollHeight: 612,
    pixelDelta: "0.0%",
    note: "Slide master and speaker notes preserved byte-for-byte.",
  },
  {
    number: "02",
    title: "Q3 Results",
    status: "Revised",
    changes: [
      { kind: "removed", text: "Growth remained below target." },
      { kind: "added", text: "EMEA outperformed plan by 2.8 points." },
      { kind: "changed", text: "Revenue callout: $17.9M → $18.4M" },
    ],
    scrollHeight: 698,
    pixelDelta: "0.7%",
    note: "Chart series refreshed; speaker notes preserved.",
  },
  {
    number: "03",
    title: "Operating Model",
    status: "Needs attention",
    changes: [
      { kind: "added", text: "Regional ownership map updated." },
      { kind: "changed", text: "Approval path: CFO → Board" },
    ],
    scrollHeight: 744,
    pixelDelta: "1.9%",
    note: "SmartArt diagram retained as a flattened image; editability is not guaranteed.",
    smartArt: true,
  },
];

const REDACTION_CHECKS: RedactionCheck[] = [
  {
    label: "Underlying text streams scrubbed",
    result: "PASS",
    detail: "Content streams rewritten; no source glyphs remain inside either redaction rectangle.",
  },
  {
    label: "XMP stripped",
    result: "PASS",
    detail: "XMP packet, document properties and incremental-save history removed.",
  },
  {
    label: "Embedded attachments cleared",
    result: "PASS",
    detail: "0 embedded files, 0 hidden annotation layers across 3 pages.",
  },
  {
    label: "Re-extraction leakage check",
    result: "VERIFIED",
    detail: "Docling + PyMuPDF re-extraction of all pages: 0 bytes leaked.",
  },
  {
    label: "Rendered page verification",
    result: "PASS",
    detail: "Raster diff confined to redaction boxes; no black-box overlay used.",
  },
];

const styles = `
.faw-root, .faw-root * { box-sizing: border-box; }
.faw-root {
  --faw-gutter: 12px;
  width: 100%; max-width: 100%; min-width: 0; min-height: 0; max-height: 100%;
  display: flex; flex-direction: column; gap: 14px;
  /* pb-6: keep the last diff row clear of the drawer edge. */
  padding: 0 var(--faw-gutter) 24px;
  overflow-y: auto; overscroll-behavior: contain;
  color: var(--ink); font-family: var(--font-ui); font-size: 13px; line-height: 1.5;
  container-type: inline-size;
}
.faw-root button { font: inherit; color: inherit; }
.faw-root code, .faw-root pre { font-family: var(--font-mono); }
.faw-wrap { min-width: 0; overflow-wrap: anywhere; word-break: break-word; }
.faw-panel { min-width: 0; }
.faw-section { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
.faw-card {
  min-width: 0; border-radius: var(--radius-card); border: 1px solid var(--border);
  background: var(--surface); padding: 14px;
}
.faw-card-2 {
  min-width: 0; border-radius: var(--radius-control); border: 1px solid var(--border);
  background: var(--surface-2); padding: 10px 12px;
}
.faw-overline {
  display: flex; align-items: center; flex-wrap: wrap; gap: 6px;
  color: var(--ink-secondary); font-size: 11px; font-weight: 700; letter-spacing: 0.1em;
  text-transform: uppercase;
}
.faw-title { margin: 4px 0 0; font-size: 19px; line-height: 1.25; font-weight: 700; letter-spacing: -0.02em; }
.faw-subtitle { margin: 4px 0 0; color: var(--ink-secondary); font-size: 12px; }
.faw-header { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
.faw-title-row { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: 10px 16px; min-width: 0; }
.faw-heading-icon {
  display: flex; align-items: center; justify-content: center; flex: 0 0 auto;
  width: 32px; height: 32px; border-radius: var(--radius-control);
  color: var(--accent); background: var(--accent-soft); border: 1px solid var(--border-strong);
}
.faw-heading-line { display: flex; align-items: center; gap: 10px; min-width: 0; }
.faw-header-side { display: flex; flex-direction: column; align-items: flex-end; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }
.faw-header-pills { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: 6px; min-width: 0; max-width: 100%; }
.faw-header-pill {
  display: inline-flex; align-items: center; gap: 6px; min-width: 0; max-width: 100%;
  padding: 5px 10px; border-radius: var(--radius-pill);
  border: 1px solid var(--border-strong); background: var(--surface-solid);
  color: var(--ink-secondary); font-size: 11px; font-weight: 600; white-space: nowrap;
}
.faw-verified-pill { color: var(--success); }
.faw-proposal-pill::before {
  content: ""; width: 6px; height: 6px; flex: 0 0 auto; border-radius: 50%; background: var(--warning);
}
.faw-proposal-pill[data-state="approved"] { color: var(--success); }
.faw-proposal-pill[data-state="approved"]::before { background: var(--success); }
.faw-proposal-pill[data-state="changes-requested"] { color: var(--danger); }
.faw-proposal-pill[data-state="changes-requested"]::before { background: var(--danger); }
.faw-review-actions { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }
.faw-review-primary, .faw-review-secondary {
  display: inline-flex; align-items: center; justify-content: center; gap: 7px;
  min-height: 32px; padding: 6px 12px; border-radius: var(--radius-control);
  font-size: 11px; font-weight: 700; cursor: pointer; white-space: nowrap;
}
/* Fixed high-contrast pairs: 9.08:1 (light) and 9.27:1 (dark). Theme
   overrides of --accent-btn-ink must never wash out the primary action. */
.faw-review-primary {
  border: 1px solid #173fa8; background: #173fa8; color: #ffffff;
}
.faw-review-primary:hover { background: #12348f; border-color: #12348f; color: #ffffff; }
:root[data-color-mode="dark"] .faw-review-primary {
  border-color: #64b8ff; background: #64b8ff; color: #070a12;
}
:root[data-color-mode="dark"] .faw-review-primary:hover {
  background: #8fd0ff; border-color: #8fd0ff; color: #070a12;
}
.faw-review-secondary {
  border: 1px solid var(--border-strong); background: var(--surface); color: var(--ink-secondary);
}
.faw-review-primary:disabled, .faw-review-secondary:disabled {
  background: var(--surface-2);
  color: var(--ink-secondary);
  border: 1px solid var(--border-strong);
  opacity: 0.88;
  cursor: not-allowed;
}
.faw-demo-banner {
  display: flex; align-items: flex-start; gap: 10px; min-width: 0;
  padding: 12px 14px; border: 1px solid var(--warning); border-left: 3px solid var(--warning);
  border-radius: var(--radius-card); background: var(--surface-2); color: var(--ink);
  font-size: 12px; line-height: 1.5;
}
.faw-demo-banner svg { flex: 0 0 auto; margin-top: 2px; color: var(--warning); }
.faw-demo-banner strong { display: block; font-size: 12.5px; letter-spacing: 0.01em; }
.faw-demo-banner span { display: block; margin-top: 2px; color: var(--ink-secondary); }
.faw-review-secondary:hover { background: var(--surface-hover); color: var(--ink); }
.faw-original {
  display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center;
  gap: 12px; padding: 12px; border-radius: var(--radius-card);
  border: 1px solid var(--border-strong); background: var(--surface-solid);
}
.faw-original-icon {
  display: flex; align-items: center; justify-content: center; width: 30px; height: 30px;
  border-radius: var(--radius-control); color: var(--success);
  background: var(--accent-soft); border: 1px solid var(--border);
}
.faw-original-copy { min-width: 0; }
.faw-hash {
  display: block; margin-top: 5px; max-width: 100%;
  color: var(--ink); font-size: 11px; line-height: 1.55; letter-spacing: 0.01em;
  overflow-wrap: anywhere;
}
.faw-original-meta {
  display: flex; flex-wrap: wrap; gap: 4px 8px; margin-top: 5px;
  color: var(--ink-secondary); font-size: 11px;
}
.faw-copy {
  display: inline-flex; align-items: center; justify-content: center;
  width: 30px; height: 30px; padding: 0; border-radius: var(--radius-control);
  border: 1px solid transparent; background: transparent;
  color: var(--ink-secondary); opacity: 0.75; cursor: pointer;
}
.faw-copy:hover { background: var(--surface-hover); border-color: var(--border); color: var(--ink); opacity: 1; }
.faw-button:focus-visible, .faw-tab:focus-visible, .faw-copy:focus-visible,
.faw-review-primary:focus-visible, .faw-review-secondary:focus-visible {
  outline: 2px solid var(--focus-ring); outline-offset: 2px;
}
.faw-gate {
  display: flex; flex-direction: column; gap: 9px; padding: 11px 12px;
  border-radius: var(--radius-card); border: 1px solid var(--warning);
  background: var(--surface-2);
}
.faw-gate-heading { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-width: 0; color: var(--warning); }
.faw-gate-heading strong { color: var(--ink); font-size: 12px; }
.faw-gate-note { color: var(--ink-secondary); font-size: 11px; }
.faw-gate-items { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 148px), 1fr)); gap: 7px; }
.faw-gate-item {
  display: flex; flex-direction: column; gap: 3px; min-width: 0; padding: 7px 9px;
  border: 1px solid var(--border); border-radius: var(--radius-control); background: var(--surface-solid);
}
.faw-gate-item-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; min-width: 0; }
.faw-gate-label { color: var(--ink-secondary); font-size: 11px; font-weight: 600; }
.faw-gate-detail { color: var(--ink-secondary); font-size: 11px; line-height: 1.4; }
.faw-status {
  display: inline-flex; align-items: center; gap: 4px; flex: 0 0 auto;
  padding: 2px 7px; border-radius: var(--radius-pill);
  border: 1px solid transparent; font-size: 11px; font-weight: 700; letter-spacing: 0.02em;
}
.faw-status-clean { color: var(--success); background: var(--accent-soft); border-color: var(--border-strong); }
.faw-status-warn { color: var(--warning); background: var(--surface-hover); border-color: var(--border-strong); }
.faw-status-danger { color: var(--danger); background: var(--danger-bg); border-color: var(--border-strong); }
.faw-tabs {
  display: flex; flex-wrap: wrap; gap: 6px; padding: 5px;
  border: 1px solid var(--border-strong); border-radius: var(--radius-card); background: var(--surface-solid);
}
.faw-tab {
  display: inline-flex; align-items: center; justify-content: center; gap: 7px;
  flex: 1 1 150px; min-width: 0; min-height: 34px; padding: 7px 10px;
  border: 1px solid transparent; border-radius: var(--radius-control);
  background: transparent; color: var(--ink-secondary); font-size: 12px; font-weight: 600;
  cursor: pointer; text-align: center;
}
.faw-tab:hover { background: var(--surface-hover); color: var(--ink); }
.faw-tab[aria-selected="true"] {
  background: var(--accent-soft); border-color: var(--border-strong); color: var(--ink);
  box-shadow: var(--shadow-sheet);
}
.faw-tab-count { color: var(--ink-secondary); font-family: var(--font-mono); font-size: 11px; }
.faw-toolbar { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 8px; min-width: 0; }
.faw-segmented {
  display: inline-flex; gap: 3px; padding: 3px; border-radius: var(--radius-control);
  border: 1px solid var(--border); background: var(--surface-2);
}
.faw-button {
  display: inline-flex; align-items: center; justify-content: center; gap: 6px;
  min-height: 27px; padding: 4px 9px; border-radius: 5px;
  border: 1px solid transparent; background: transparent; color: var(--ink-secondary);
  font-size: 11px; font-weight: 600; cursor: pointer;
}
.faw-button:hover { color: var(--ink); background: var(--surface-hover); }
.faw-button[aria-pressed="true"] {
  color: var(--ink); background: var(--surface-solid); border-color: var(--border-strong);
}
.faw-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 320px), 1fr)); gap: 10px; min-width: 0; }
.faw-doc-card { display: flex; flex-direction: column; gap: 8px; min-width: 0; padding: 12px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface-solid); }
.faw-doc-head { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 6px; min-width: 0; }
.faw-doc-head strong { font-size: 12px; }
.faw-block { min-width: 0; padding: 9px 0; border-top: 1px solid var(--border); }
.faw-block:first-of-type { border-top: 0; padding-top: 2px; }
.faw-block-title { color: var(--ink-secondary); font-size: 11px; font-weight: 700; letter-spacing: 0.08em; text-transform: uppercase; }
.faw-prose { margin: 6px 0 0; color: var(--ink); font-family: var(--font-serif); font-size: 13px; line-height: 1.75; }
.faw-token-ins {
  color: var(--success); text-decoration: underline; text-decoration-thickness: 1px; text-underline-offset: 3px;
  background: var(--accent-soft); border-radius: 3px; padding: 0 2px;
}
.faw-token-del { color: var(--danger); text-decoration: line-through; text-decoration-thickness: 1px; background: var(--danger-bg); border-radius: 3px; padding: 0 2px; }
.faw-token-meta {
  display: inline-flex; align-items: center; margin-left: 4px; padding: 0 5px;
  border-radius: var(--radius-pill); border: 1px solid var(--border);
  color: var(--ink-secondary); background: var(--surface-2);
  font-family: var(--font-mono); font-size: 11px; white-space: normal; overflow-wrap: anywhere;
}
.faw-comment {
  display: flex; gap: 8px; align-items: flex-start; min-width: 0; margin-top: 8px; padding: 9px 10px;
  border-left: 2px solid var(--presence); border-radius: 0 var(--radius-control) var(--radius-control) 0;
  background: var(--presence-soft); color: var(--ink);
}
.faw-comment svg { flex: 0 0 auto; margin-top: 1px; color: var(--presence); }
.faw-comment-body { min-width: 0; }
.faw-comment-quote { display: block; margin-top: 2px; color: var(--ink-secondary); font-size: 11px; font-style: italic; }
.faw-ooxml { display: flex; flex-direction: column; gap: 6px; min-width: 0; padding: 11px 12px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--code-bg); }
.faw-ooxml code { display: block; min-width: 0; color: var(--ink-secondary); font-size: 11px; line-height: 1.6; overflow-wrap: anywhere; }
.faw-ooxml .faw-ins-code { color: var(--success); }
.faw-ooxml .faw-del-code { color: var(--danger); }
.faw-scanbar {
  display: flex; align-items: center; flex-wrap: wrap; gap: 8px 12px; min-width: 0; padding: 10px 12px;
  border: 1px solid var(--border-strong); border-radius: var(--radius-card); background: var(--surface-solid);
}
.faw-scanbar strong { display: inline-flex; align-items: center; gap: 6px; font-size: 11px; }
.faw-scanbar strong svg { color: var(--accent); }
.faw-scan-code { color: var(--ink); font-family: var(--font-mono); font-size: 11px; overflow-wrap: anywhere; }
.faw-table-wrap { width: 100%; min-width: 0; }
.faw-table { width: 100%; table-layout: fixed; border-collapse: separate; border-spacing: 0; border: 1px solid var(--border); border-radius: var(--radius-card); overflow: hidden; background: var(--surface-solid); }
.faw-table th, .faw-table td { min-width: 0; padding: 9px 10px; text-align: left; vertical-align: top; overflow-wrap: anywhere; }
.faw-table thead th { color: var(--ink-secondary); background: var(--surface-2); font-size: 11px; font-weight: 700; letter-spacing: 0.04em; text-transform: uppercase; border-bottom: 1px solid var(--border); }
.faw-table tbody td { color: var(--ink-secondary); font-size: 11px; border-bottom: 1px solid var(--border); }
.faw-table tbody tr:last-child td { border-bottom: 0; }
.faw-table tbody tr:hover td { background: var(--surface-hover); }
.faw-table .faw-col-cell { width: 7%; }
.faw-table .faw-col-formula { width: 20%; }
.faw-table .faw-col-delta { width: 18%; }
.faw-table .faw-col-impact { width: 21%; }
.faw-table .faw-col-scan { width: 11%; }
.faw-cell-id { color: var(--accent); font-family: var(--font-mono); font-size: 11px; font-weight: 700; }
.faw-formula { color: var(--ink); font-family: var(--font-mono); font-size: 10.5px; }
.faw-formula-old { display: block; color: var(--muted); text-decoration: line-through; }
.faw-formula-new { display: block; margin-top: 4px; }
.faw-delta { color: var(--success); font-family: var(--font-mono); font-size: 11px; font-weight: 700; }
.faw-delta-sub { display: block; margin-top: 3px; color: var(--ink-secondary); font-family: var(--font-ui); font-size: 11px; font-weight: 400; }
.faw-note-list { display: flex; flex-direction: column; gap: 5px; margin: 0; padding: 0; list-style: none; }
.faw-note-list li { display: flex; gap: 6px; min-width: 0; }
.faw-slide-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 270px), 1fr)); gap: 10px; min-width: 0; }
.faw-slide-card { display: flex; flex-direction: column; gap: 9px; min-width: 0; padding: 12px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface-solid); }
.faw-slide-visual {
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
  min-height: 66px; padding: 10px; border-radius: var(--radius-control);
  border: 1px solid var(--border-strong); background: var(--surface-2);
}
.faw-slide-num { color: var(--ink-secondary); font-family: var(--font-mono); font-size: 11px; letter-spacing: 0.08em; }
.faw-slide-title { margin-top: 2px; color: var(--ink); font-size: 13px; font-weight: 700; }
.faw-mini-bar { width: 52px; height: 3px; border-radius: var(--radius-pill); background: var(--accent); flex: 0 0 auto; }
.faw-change { display: flex; gap: 6px; align-items: flex-start; min-width: 0; font-size: 11px; line-height: 1.5; }
.faw-change-mark { flex: 0 0 auto; width: 12px; font-family: var(--font-mono); font-weight: 700; }
.faw-change-add .faw-change-mark { color: var(--success); }
.faw-change-remove .faw-change-mark { color: var(--danger); }
.faw-change-change .faw-change-mark { color: var(--warning); }
.faw-geometry { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 5px; padding-top: 8px; border-top: 1px solid var(--border); color: var(--ink-secondary); font-size: 11px; }
.faw-geometry code { color: var(--ink); font-size: 10.5px; }
.faw-warning-pill {
  display: inline-flex; align-items: center; gap: 5px; align-self: flex-start;
  padding: 4px 9px; border-radius: var(--radius-pill); border: 1px solid var(--warning);
  color: var(--warning); background: var(--surface-hover); font-size: 11px; font-weight: 700;
}
.faw-redaction-list { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
.faw-redaction-row {
  display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: start; gap: 10px;
  min-width: 0; padding: 11px 12px; border: 1px solid var(--border); border-radius: var(--radius-control); background: var(--surface-solid);
}
.faw-redaction-check { display: flex; align-items: center; justify-content: center; width: 21px; height: 21px; border-radius: 50%; color: var(--success); background: var(--accent-soft); border: 1px solid var(--border-strong); }
.faw-redaction-body { min-width: 0; }
.faw-redaction-body strong { display: block; color: var(--ink); font-size: 12px; }
.faw-redaction-body span { display: block; margin-top: 3px; color: var(--ink-secondary); font-size: 11px; }
.faw-callout { display: flex; align-items: flex-start; gap: 8px; padding: 10px 12px; border: 1px solid var(--border-strong); border-left: 2px solid var(--danger); border-radius: var(--radius-card); background: var(--danger-bg); color: var(--ink); font-size: 11px; }
.faw-callout svg { flex: 0 0 auto; margin-top: 1px; color: var(--danger); }
.faw-leak-banner {
  display: flex; align-items: center; flex-wrap: wrap; gap: 8px 12px; min-width: 0;
  padding: 11px 12px; border: 1px solid var(--border-strong); border-radius: var(--radius-card); background: var(--surface-solid);
}
.faw-leak-value { color: var(--success); font-family: var(--font-mono); font-size: 15px; font-weight: 700; }
.faw-footer { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 12px; min-width: 0; color: var(--ink-secondary); font-size: 11px; }
.faw-footer-sep { width: 3px; height: 3px; border-radius: 50%; background: var(--muted); flex: 0 0 auto; }
.faw-muted { color: var(--muted); }
.faw-secondary { color: var(--ink-secondary); }
.faw-mono { font-family: var(--font-mono); }
@container (max-width: 640px) {
  .faw-original { grid-template-columns: auto minmax(0, 1fr); }
  .faw-copy { grid-column: 1 / -1; }
  .faw-redaction-row { grid-template-columns: auto minmax(0, 1fr); }
  .faw-redaction-row .faw-status { grid-column: 2; justify-self: start; }
}
@container (max-width: 900px) {
  .faw-table, .faw-table tbody, .faw-table tr, .faw-table td { display: block; width: 100%; }
  .faw-table thead { display: none; }
  .faw-table { border: 0; border-radius: 0; background: transparent; }
  .faw-table tr { margin-bottom: 9px; padding: 9px 11px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface-solid); }
  .faw-table td { display: grid; grid-template-columns: minmax(96px, 0.34fr) minmax(0, 1fr); gap: 8px; padding: 5px 0; border-bottom: 1px dashed var(--border); }
  .faw-table td::before { content: attr(data-label); color: var(--ink-secondary); font-size: 11px; font-weight: 700; letter-spacing: 0.06em; text-transform: uppercase; }
  .faw-table td:last-child { border-bottom: 0; }
  .faw-table tbody tr:hover td { background: transparent; }
}
`;

function TrackSegmentView({ segment }: { segment: TrackSegment }): React.ReactElement {
  if (segment.kind === "same") return <>{segment.text}</>;
  const isInsertion = segment.kind === "ins";
  return (
    <>
      <span className={isInsertion ? "faw-token-ins" : "faw-token-del"} data-track={isInsertion ? "w:ins" : "w:del"}>
        {segment.text}
      </span>
      {segment.author && segment.timestamp ? (
        <span className="faw-token-meta" title={`${isInsertion ? "w:ins" : "w:del"} · ${segment.author} · ${segment.timestamp}`}>
          {isInsertion ? "w:ins" : "w:del"} · {segment.author} · {segment.timestamp}
        </span>
      ) : null}
    </>
  );
}

function DocxView(): React.ReactElement {
  const [layout, setLayout] = useState<"split" | "inline">("split");

  return (
    <div className="faw-section" data-testid="docx-redline">
      <div className="faw-toolbar">
        <SectionHeader as="div" className="faw-overline" icon={<GitCompareArrows size={13} />}>
          OOXML Track Changes · word/document.xml
        </SectionHeader>
        <div className="faw-segmented" aria-label="Redline layout">
          <button
            type="button"
            className="faw-button"
            aria-pressed={layout === "split"}
            onClick={() => setLayout("split")}
            data-testid="docx-side-by-side"
          >
            <Columns2 size={13} /> Side-by-side
          </button>
          <button
            type="button"
            className="faw-button"
            aria-pressed={layout === "inline"}
            onClick={() => setLayout("inline")}
            data-testid="docx-inline"
          >
            <AlignLeft size={13} /> Inline
          </button>
        </div>
      </div>

      <div className={layout === "split" ? "faw-grid" : "faw-section"}>
        {layout === "split" ? (
          <>
            <div className="faw-doc-card" data-testid="docx-original-column">
              <div className="faw-doc-head">
                <strong>Original · immutable</strong>
                <span className="faw-status faw-status-clean">Read-only</span>
              </div>
              {DOCX_BLOCKS.map((block) => (
                <div className="faw-block" key={block.id}>
                  <div className="faw-block-title">{block.section}</div>
                  <p className="faw-prose">
                    {block.segments.map((segment, index) =>
                      segment.kind === "ins" ? null : (
                        <TrackSegmentView key={`${block.id}-o-${index}`} segment={segment} />
                      ),
                    )}
                  </p>
                </div>
              ))}
            </div>
            <div className="faw-doc-card" data-testid="docx-proposed-column">
              <div className="faw-doc-head">
                <strong>Proposal · tracked changes</strong>
                <span className="faw-muted faw-mono">3 revisions · 2 authors</span>
              </div>
              {DOCX_BLOCKS.map((block) => (
                <div className="faw-block" key={block.id}>
                  <div className="faw-block-title">{block.section}</div>
                  <p className="faw-prose">
                    {block.segments.map((segment, index) => (
                      <TrackSegmentView key={`${block.id}-p-${index}`} segment={segment} />
                    ))}
                  </p>
                  {block.comment ? (
                    <div className="faw-comment" data-testid="docx-inline-comment">
                      <MessageSquare size={14} />
                      <div className="faw-comment-body">
                        <span className="faw-overline">Inline comment · {block.comment.author} · {block.comment.timestamp}</span>
                        <div>“{block.comment.quote}”</div>
                        <span className="faw-comment-quote">{block.comment.body}</span>
                      </div>
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          </>
        ) : (
          <div className="faw-doc-card" data-testid="docx-inline-redline">
            <div className="faw-doc-head">
              <strong>Inline redline · all tracked changes</strong>
              <span className="faw-muted faw-mono">Preserves author + timestamp</span>
            </div>
            {DOCX_BLOCKS.map((block) => (
              <div className="faw-block" key={block.id}>
                <div className="faw-block-title">{block.section}</div>
                <p className="faw-prose">
                  {block.segments.map((segment, index) => (
                    <TrackSegmentView key={`${block.id}-i-${index}`} segment={segment} />
                  ))}
                </p>
                {block.comment ? (
                  <div className="faw-comment" data-testid="docx-inline-comment">
                    <MessageSquare size={14} />
                    <div className="faw-comment-body">
                      <span className="faw-overline">Inline comment · {block.comment.author} · {block.comment.timestamp}</span>
                      <div>“{block.comment.quote}”</div>
                      <span className="faw-comment-quote">{block.comment.body}</span>
                    </div>
                  </div>
                ) : null}
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="faw-ooxml" data-testid="docx-ooxml-track-changes">
        <span className="faw-overline">Raw OOXML evidence · preserved nodes</span>
        <code className="faw-ins-code">{'<w:ins w:author="Elena Ruiz" w:date="2026-03-04T09:42:18Z">audited</w:ins>'}</code>
        <code className="faw-del-code">{'<w:del w:author="Elena Ruiz" w:date="2026-03-04T09:40:52Z">unaudited</w:del>'}</code>
        <span className="faw-muted">Existing tracked changes, styles, headers, footnotes and figures are preserved; no flattening.</span>
      </div>
    </div>
  );
}

function XlsxView(): React.ReactElement {
  return (
    <div className="faw-section" data-testid="xlsx-formulas">
      <div className="faw-toolbar">
        <SectionHeader as="div" className="faw-overline" icon={<Table2 size={13} />}>
          Sheet “Revenue Model” · 4 modified cells
        </SectionHeader>
        <span className="faw-status faw-status-clean"><Check size={10} strokeWidth={2.5} /> Recalculated · cached values ignored</span>
      </div>

      <div className="faw-scanbar" data-testid="xlsx-error-scan">
        <strong><ScanLine size={14} /> Error Scan</strong>
        <code className="faw-scan-code">#REF!/#DIV/0!/#VALUE!/#N/A: 0</code>
        <code className="faw-scan-code faw-muted">#NAME?: 0</code>
        <span className="faw-secondary">Sandboxed LibreOffice UNO · 2026-03-04T10:12Z</span>
      </div>

      <div className="faw-table-wrap">
        <table className="faw-table">
          <thead>
            <tr>
              <th className="faw-col-cell" scope="col">Cell</th>
              <th className="faw-col-formula" scope="col">Previous Formula</th>
              <th className="faw-col-formula" scope="col">New Formula</th>
              <th className="faw-col-delta" scope="col">Recalculated Value Delta</th>
              <th className="faw-col-impact" scope="col">Dependency Impact</th>
              <th className="faw-col-scan" scope="col">Error Scan</th>
            </tr>
          </thead>
          <tbody>
            {XLSX_CHANGES.map((change) => (
              <tr key={change.cell} data-cell={change.cell}>
                <td data-label="Cell"><span className="faw-cell-id">{change.cell}</span></td>
                <td data-label="Previous formula">
                  <span className="faw-formula faw-formula-old">{change.previousFormula}</span>
                  <span className="faw-delta-sub">value {change.previousValue}</span>
                </td>
                <td data-label="New formula">
                  <span className="faw-formula faw-formula-new">{change.newFormula}</span>
                  <span className="faw-delta-sub">value {change.newValue}</span>
                </td>
                <td data-label="Recalculated value delta">
                  <span className="faw-delta">{change.delta}</span>
                </td>
                <td data-label="Dependency impact">{change.impact}</td>
                <td data-label="Error scan"><span className="faw-status faw-status-clean"><Check size={10} strokeWidth={2.5} /> {change.errorScan}</span></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div className="faw-card-2 faw-wrap">
        <span className="faw-overline">Reconciliation</span>
        <div className="faw-secondary">Sum of totals: <span className="faw-mono faw-delta">18,420,000</span> original vs <span className="faw-mono faw-delta">18,420,000</span> recalculated · PASS</div>
        <div className="faw-muted">Macros disabled · external workbook links and Power Query refresh blocked by the Office Safety Gate.</div>
      </div>
    </div>
  );
}

function PptxView(): React.ReactElement {
  return (
    <div className="faw-section" data-testid="pptx-slides">
      <div className="faw-toolbar">
        <SectionHeader as="div" className="faw-overline" icon={<Presentation size={13} />}>
          Slide-order + semantic diff · 3 slides compared
        </SectionHeader>
        <span className="faw-secondary faw-mono">Geometry rule: scrollHeight &lt;= 720px</span>
      </div>

      <div className="faw-slide-grid">
        {PPTX_SLIDES.map((slide) => {
          const overflow = slide.scrollHeight > 720;
          return (
            <article className="faw-slide-card" key={slide.number} data-testid={`pptx-slide-${slide.number}`}>
              <div className="faw-slide-visual">
                <div className="faw-wrap">
                  <div className="faw-slide-num">SLIDE {slide.number}</div>
                  <div className="faw-slide-title">{slide.title}</div>
                </div>
                <div className="faw-mini-bar" aria-hidden="true" />
              </div>
              <div className="faw-doc-head">
                <span className="faw-overline">Semantic diff</span>
                <span className={`faw-status ${overflow ? "faw-status-warn" : "faw-status-clean"}`}>
                  {overflow ? <AlertTriangle size={10} /> : <Check size={10} strokeWidth={2.5} />}
                  {slide.status}
                </span>
              </div>
              {slide.changes.length > 0 ? (
                <ul className="faw-note-list">
                  {slide.changes.map((change) => (
                    <li className={`faw-change faw-change-${change.kind}`} key={`${slide.number}-${change.text}`}>
                      <span className="faw-change-mark" aria-hidden="true">{change.kind === "added" ? "+" : change.kind === "removed" ? "−" : "~"}</span>
                      <span className="faw-wrap">{change.text}</span>
                    </li>
                  ))}
                </ul>
              ) : (
                <span className="faw-muted">No text or shape changes.</span>
              )}
              {slide.smartArt ? (
                <span className="faw-warning-pill" data-testid="pptx-smartart-warning">
                  <AlertTriangle size={11} /> SmartArt warning · flattened image
                </span>
              ) : null}
              <div className="faw-geometry" data-testid="pptx-geometry-check">
                <span>Geometry · rendered PNG delta {slide.pixelDelta}</span>
                <code className={overflow ? "faw-status faw-status-warn" : "faw-status faw-status-clean"}>
                  {overflow ? `${slide.scrollHeight}px > 720px · ${slide.scrollHeight - 720}px overflow` : `${slide.scrollHeight}px <= 720px`}
                </code>
              </div>
              <span className="faw-muted">{slide.note}</span>
            </article>
          );
        })}
      </div>

      <div className="faw-card-2 faw-wrap">
        <span className="faw-overline">Headless layout verification</span>
        <div className="faw-secondary">Rule: <code className="faw-mono">scrollHeight &lt;= 720px</code> on every slide canvas. 1 shape overflow flagged on slide 03 for review.</div>
        <div className="faw-muted">Slide masters, charts and speaker notes retained; original .pptx preserved for rollback.</div>
      </div>
    </div>
  );
}

function PdfView(): React.ReactElement {
  return (
    <div className="faw-section" data-testid="pdf-redaction">
      <div className="faw-toolbar">
        <SectionHeader as="div" className="faw-overline" icon={<ShieldCheck size={13} />}>
          True content-scrubbing redaction · 3 pages · 2 regions
        </SectionHeader>
        <span className="faw-status faw-status-clean"><Check size={10} strokeWidth={2.5} /> Signed PDF: none detected</span>
      </div>

      <div className="faw-leak-banner" data-testid="pdf-reextraction-leak-check">
        <ShieldCheck size={18} />
        <strong className="faw-wrap">Re-extraction leakage check: 0 bytes leaked</strong>
        <span className="faw-leak-value">0 bytes</span>
        <span className="faw-muted">Docling + PyMuPDF · all pages re-extracted after scrub</span>
      </div>

      <div className="faw-redaction-list">
        {REDACTION_CHECKS.map((check) => (
          <div className="faw-redaction-row" key={check.label} data-testid="pdf-redaction-check">
            <span className="faw-redaction-check"><Check size={12} strokeWidth={2.5} /></span>
            <div className="faw-redaction-body">
              <strong>{check.label}</strong>
              <span>{check.detail}</span>
            </div>
            <span className="faw-status faw-status-clean">{check.result}</span>
          </div>
        ))}
      </div>

      <div className="faw-callout" data-testid="pdf-no-black-box-overlay">
        <AlertTriangle size={14} />
        <span><strong>Never a black-box overlay.</strong> Redaction rewrote the page content streams, stripped XMP metadata and incremental-save history, then re-rendered and re-extracted every page to verify zero leakage.</span>
      </div>

      <div className="faw-card-2 faw-wrap">
        <span className="faw-overline">Redaction regions</span>
        <div className="faw-secondary faw-mono">p.2 rect(96, 284, 420, 302) · p.3 rect(72, 518, 510, 534)</div>
        <div className="faw-muted">Region text is not retained in the staged PDF; region coordinates are audit metadata only.</div>
      </div>
    </div>
  );
}

export const FormatAwareDiffViewer: React.FC<FormatAwareDiffViewerProps> = ({
  initialFormat = "docx",
  className = "",
}) => {
  const [format, setFormat] = useState<FormatKey>(initialFormat);
  const [copied, setCopied] = useState(false);
  const reviewState: ReviewState = "awaiting";
  const panelId = useId();
  const tabId = useId();
  const active = FORMATS.find((item) => item.key === format) ?? FORMATS[0];
  const quarantined = GATE_ITEMS.filter((item) => item.status === "Quarantined").length;
  const proposalLabel = "Proposal · preview only · not staged";

  const copyHash = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(active.originalHash);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      setCopied(false);
    }
  };

  const onTabKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>, index: number): void => {
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (step === 0) return;
    event.preventDefault();
    const nextIndex = (index + step + FORMATS.length) % FORMATS.length;
    const next = FORMATS[nextIndex];
    setFormat(next.key);
    const buttons = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    buttons?.[nextIndex]?.focus();
  };

  return (
    <section
      className={`faw-root faw-wrap pb-6 ${className}`.trim()}
      data-testid="format-aware-diff-viewer"
      data-demo="true"
      aria-label="Format-Aware Office Diff Viewer (preview, demo data)"
    >
      <style>{styles}</style>
      <div className="faw-demo-banner" data-demo="true" data-testid="diff-demo-banner" role="note">
        <AlertTriangle size={15} />
        <div className="faw-wrap">
          <strong>Preview · Demo Data</strong>
          <span>
            Every file, hash, safety-gate result and redaction check below is sample content, not a real
            staged revision. Approve &amp; Stage Revision and Request Changes are disabled until this view
            is bound to a staged-revision command.
          </span>
        </div>
      </div>
      <div className="faw-header">
        <div className="faw-title-row">
          <div className="faw-heading-line">
            <span className="faw-heading-icon"><GitCompareArrows size={17} /></span>
            <div className="faw-wrap">
              <SectionHeader as="div" className="faw-overline">
                Office artifacts · format-aware diff &amp; human review
              </SectionHeader>
              <SectionHeader as="h2" className="faw-title">Format-Aware Diff</SectionHeader>
              <p className="faw-subtitle">Illustrative preview diff — not bound to a live staged revision.</p>
            </div>
          </div>
          <div className="faw-header-side">
            <div className="faw-header-pills">
              <span className="faw-header-pill faw-proposal-pill" data-testid="diff-sha256-status">
                <ShieldCheck size={11} /> SAMPLE DIGEST (PREVIEW)
              </span>
              <span
                className="faw-header-pill faw-proposal-pill"
                data-state={reviewState}
                data-testid="diff-proposal-status"
                aria-live="polite"
              >
                {proposalLabel}
              </span>
            </div>
            <div className="faw-review-actions" role="group" aria-label="Proposal review actions (disabled in preview)">
              <button
                type="button"
                className="faw-review-primary"
                disabled
                aria-disabled="true"
                aria-pressed={false}
                title="Disabled: preview data is not bound to a staged revision"
                data-testid="diff-approve-stage"
              >
                <Check size={14} strokeWidth={2.5} /> Approve &amp; Stage Revision
              </button>
              <button
                type="button"
                className="faw-review-secondary"
                disabled
                aria-disabled="true"
                aria-pressed={false}
                title="Disabled: preview data is not bound to a staged revision"
                data-testid="diff-request-changes"
              >
                <MessageSquare size={14} /> Request Changes
              </button>
            </div>
          </div>
        </div>

        <div className="faw-original" data-testid="diff-original-sha256">
          <span className="faw-original-icon"><Lock size={16} /></span>
          <div className="faw-original-copy">
            <span className="faw-overline">Immutable original · SHA-256</span>
            <HashChip
              as="code"
              className="faw-hash"
              data-testid="diff-sha256-value"
              hash={active.originalHash}
              truncate={false}
            />
            <div className="faw-original-meta">
              <span>{active.fileName}</span>
              <span>·</span>
              <span>{active.size}</span>
              <span>·</span>
              <span>content-addressed blob · ingested {active.ingested}</span>
            </div>
            <div className="faw-original-meta">
              <span className="faw-muted">Staged proposal</span>
              <HashChip
                as="code"
                className="faw-mono"
                hash={active.stagedHash}
                truncate={{ head: 24, tail: 0, fallback: "" }}
              />
            </div>
          </div>
          <button
            type="button"
            className="faw-copy"
            onClick={() => void copyHash()}
            aria-label={copied ? "Original SHA-256 copied" : "Copy original SHA-256"}
            title={copied ? "Copied" : "Copy SHA-256"}
            data-testid="diff-copy-hash"
          >
            {copied ? <Check size={14} /> : <Copy size={14} />}
          </button>
        </div>

        <div className="faw-gate" data-testid="diff-safety-gate">
          <div className="faw-gate-heading">
            {quarantined > 0 ? <ShieldAlert size={15} /> : <ShieldCheck size={15} />}
            <strong>Office Safety Gate</strong>
            <span className="faw-gate-note">
              {quarantined > 0
                ? `${quarantined} quarantined · blocked before staging`
                : "All checks clean"}
            </span>
          </div>
          <div className="faw-gate-items">
            {GATE_ITEMS.map((item) => (
              <div className="faw-gate-item" key={item.label} data-testid={`safety-gate-${item.label.toLowerCase().replace(/\s+/g, "-")}`}>
                <div className="faw-gate-item-top">
                  <span className="faw-gate-label">{item.label}</span>
                  <StatusPill status={item.status} />
                </div>
                <span className="faw-gate-detail">{item.detail}</span>
              </div>
            ))}
          </div>
        </div>
      </div>

      <div className="faw-tabs" role="tablist" aria-label="Office diff format" data-testid="diff-format-tabs">
        {FORMATS.map((item, index) => {
          const selected = item.key === format;
          const Icon = item.Icon;
          return (
            <button
              key={item.key}
              type="button"
              role="tab"
              id={`${tabId}-${item.key}`}
              className="faw-tab faw-button"
              aria-selected={selected}
              aria-controls={panelId}
              tabIndex={selected ? 0 : -1}
              data-testid={`diff-tab-${item.key}`}
              onClick={() => setFormat(item.key)}
              onKeyDown={(event) => onTabKeyDown(event, index)}
            >
              <Icon size={14} />
              <span className="faw-wrap">{item.label}</span>
              <span className="faw-tab-count">{item.extension}</span>
            </button>
          );
        })}
      </div>

      <div
        className="faw-panel"
        role="tabpanel"
        id={panelId}
        aria-labelledby={`${tabId}-${format}`}
        data-testid={`diff-panel-${format}`}
      >
        {format === "docx" ? <DocxView /> : null}
        {format === "xlsx" ? <XlsxView /> : null}
        {format === "pptx" ? <PptxView /> : null}
        {format === "pdf" ? <PdfView /> : null}
      </div>

      <footer className="faw-footer">
        <span className="faw-secondary">Original preserved for rollback</span>
        <span className="faw-footer-sep" aria-hidden="true" />
        <span>Staged changes are proposals only</span>
        <span className="faw-footer-sep" aria-hidden="true" />
        <span className="faw-mono">evidence ledger bound to source hash</span>
      </footer>
    </section>
  );
};
