import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Table2,
  Download,
  Plus,
  Maximize2,
  Minimize2,
  X,
  ChevronDown,
  Check,
  Undo2,
  Redo2,
  Rows3,
  Columns3,
  Sigma,
  Eraser,
  FileSpreadsheet,
  Upload,
  TrendingUp,
  Palette,
  ExternalLink,
} from "lucide-react";
import {
  BarChart,
  Bar,
  LineChart as RechartLineChart,
  Line,
  AreaChart as RechartAreaChart,
  Area,
  XAxis,
  YAxis,
  Tooltip,
  CartesianGrid,
  Legend,
  ResponsiveContainer,
} from "recharts";
import { useKotobaStore } from "../../../lib/store";
import type { Artifact, ExportResult } from "../../../lib/types";
import { openPathInDefaultApp } from "../../../lib/ipc";
import { colIndexToLetter, evaluateGrid } from "./formulaEngine";
import { AgentCursorOverlay } from "../../../components/AgentCursorOverlay";
import { useMenuKeyboard } from "../../../app/useMenuKeyboard";

interface SheetTab {
  name: string;
  rows: string[][];
}

/** Last path segment of an exported file, for the toast label. */
function exportFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/**
 * Workbook payload — locked to the shape the Rust exporter reads:
 * `{ "sheets": [{ "name": string, "rows": string[][] }] }`.
 * Do not add sibling keys here without updating `src-tauri/src/office/mod.rs`.
 */
interface WorkbookPayload {
  sheets: SheetTab[];
}

function parseWorkbook(contentJson: string): WorkbookPayload {
  try {
    const parsed = JSON.parse(contentJson) as Partial<WorkbookPayload>;
    if (Array.isArray(parsed.sheets) && parsed.sheets.length > 0) {
      const sheets = parsed.sheets.map((sheet, index) => ({
        name:
          typeof sheet?.name === "string" && sheet.name.trim()
            ? sheet.name
            : `Sheet ${index + 1}`,
        rows: Array.isArray(sheet?.rows)
          ? sheet.rows.map((row) => (Array.isArray(row) ? row.map((cell) => String(cell ?? "")) : []))
          : [],
      }));
      return { sheets };
    }
  } catch {
    // fall through to the starter workbook
  }
  return {
    sheets: [
      {
        name: "Sheet 1",
        rows: [
          ["Item", "Value", "Notes"],
          ["Sample A", "10", ""],
          ["Sample B", "20", ""],
          ["Total", "=SUM(B2:B3)", "Auto-calculated"],
        ],
      },
    ],
  };
}

function detectDelimiter(text: string, filename: string): string {
  const lower = filename.toLowerCase();
  if (lower.endsWith(".tsv")) return "\t";
  const firstLine = text.split(/\r?\n/, 1)[0] ?? "";
  const tabs = (firstLine.match(/\t/g) ?? []).length;
  const commas = (firstLine.match(/,/g) ?? []).length;
  return tabs > commas ? "\t" : ",";
}

function parseDelimitedText(text: string, delimiter: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let inQuotes = false;
  let i = 0;
  const pushField = () => {
    row.push(field);
    field = "";
  };
  const pushRow = () => {
    pushField();
    rows.push(row);
    row = [];
  };
  while (i < text.length) {
    const ch = text[i];
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          field += '"';
          i += 2;
          continue;
        }
        inQuotes = false;
        i += 1;
        continue;
      }
      field += ch;
      i += 1;
      continue;
    }
    if (ch === '"' && field === "") {
      inQuotes = true;
      i += 1;
      continue;
    }
    if (ch === delimiter) {
      pushField();
      i += 1;
      continue;
    }
    if (ch === "\r") {
      if (text[i + 1] === "\n") i += 1;
      pushRow();
      i += 1;
      continue;
    }
    if (ch === "\n") {
      pushRow();
      i += 1;
      continue;
    }
    field += ch;
    i += 1;
  }
  if (field !== "" || row.length > 0) {
    pushRow();
  }
  while (rows.length > 0) {
    const last = rows[rows.length - 1];
    if (last.length === 1 && last[0] === "" && (text.endsWith("\n") || text.endsWith("\r"))) {
      rows.pop();
    } else {
      break;
    }
  }
  return rows;
}

type ChartKind = "bar" | "line" | "area";

const CHART_COLORS = ["#7fd1b9", "#b982f6", "#67d5f7", "#64b8ff"];

function conditionalCellBackground(numericValue: number, maxAbs: number): string {
  const ratio = maxAbs > 0 ? Math.min(1, Math.abs(numericValue) / maxAbs) : 0;
  const alpha = Math.round(8 + 20 * ratio);
  if (numericValue > 0) {
    return `color-mix(in srgb, var(--presence-mint) ${alpha}%, transparent)`;
  }
  if (numericValue < 0) {
    return `color-mix(in srgb, var(--danger) ${alpha}%, transparent)`;
  }
  return "transparent";
}

interface SheetsStudioProps {
  artifact: Artifact;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

type SaveState = "idle" | "saving" | "saved" | "error";
type ExportFormat = "xlsx" | "csv";
type CellKey = { r: number; c: number };

interface CellView {
  raw: string;
  computed: string;
  isFormula: boolean;
  isError: boolean;
  isNumeric: boolean;
}

const EMPTY_ROWS: string[][] = [[]];
const EMPTY_CELL: CellView = {
  raw: "",
  computed: "",
  isFormula: false,
  isError: false,
  isNumeric: false,
};

const MAX_UNDO = 50;

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

export const SheetsStudio: React.FC<SheetsStudioProps> = ({
  artifact,
  fullscreen,
  onToggleFullscreen,
  onClose,
}) => {
  const saveArtifact = useKotobaStore((s) => s.saveArtifact);
  const exportCurrentArtifact = useKotobaStore((s) => s.exportCurrentArtifact);
  // @ts-ignore - previewMode / exportAndOpenCurrentArtifact are added to the store by the preview-mode worker
  const previewMode = useKotobaStore((s) => s.previewMode) ?? "true_paper";
  // @ts-ignore - previewMode / exportAndOpenCurrentArtifact are added to the store by the preview-mode worker
  const exportAndOpenCurrentArtifact = useKotobaStore((s) => s.exportAndOpenCurrentArtifact);
  const agentActive = useKotobaStore((s) => s.agentActivity.active);
  const agentLabel = useKotobaStore((s) => s.agentActivity.label);
  const agentTargetKind = useKotobaStore((s) => s.agentActivity.targetKind);
  const agentActivity = { active: agentActive, label: agentLabel, targetKind: agentTargetKind };
  const initialWb = useMemo(() => parseWorkbook(artifact.content_json), [artifact.content_json]);

  const [sheets, setSheets] = useState<SheetTab[]>(initialWb.sheets);
  const [activeTabIdx, setActiveTabIdx] = useState(0);
  const [selected, setSelected] = useState<CellKey>({ r: 0, c: 0 });
  const [editing, setEditing] = useState<CellKey | null>(null);
  const [draft, setDraft] = useState("");
  const [saveState, setSaveState] = useState<SaveState>("idle");
  // The selected-cell ring draws whether or not the grid has focus, so a
  // focused grid and a blurred grid look identical (P1-3). Track focus on the
  // scroll viewport and draw a frame there: it survives scrolling, unlike an
  // outline on the (very wide) table element.
  const [gridAreaFocused, setGridAreaFocused] = useState(false);
  const [toast, setToast] = useState<{ kind: "ok" | "error"; msg: string; detail?: string; path?: string } | null>(
    null,
  );
  const [exportOpen, setExportOpen] = useState(false);
  const [renaming, setRenaming] = useState<number | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [undoStack, setUndoStack] = useState<SheetTab[][]>([]);
  const [redoStack, setRedoStack] = useState<SheetTab[][]>([]);
  const [chartOpen, setChartOpen] = useState(false);
  const [chartType, setChartType] = useState<ChartKind>("bar");
  const [conditionalFormatting, setConditionalFormatting] = useState(false);

  const gridRef = useRef<HTMLTableElement | null>(null);
  const formulaRef = useRef<HTMLInputElement | null>(null);
  const cellRefs = useRef<Map<string, HTMLTableCellElement>>(new Map());
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingSheetsRef = useRef<{ artifactId: string; sheets: SheetTab[] } | null>(null);
  // Serializes every write (debounced autosave, manual flush, unmount flush)
  // so an older payload can never land after a newer one.
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const syncedJsonRef = useRef<string>(artifact.content_json);
  const activeArtifactRef = useRef<string>(artifact.id);
  const selectedRef = useRef<CellKey>({ r: 0, c: 0 });
  const editingRef = useRef<CellKey | null>(null);
  const editSourceRef = useRef<"grid" | "formula">("grid");
  const cancelRenameRef = useRef(false);
  const exportMenuRef = useRef<HTMLDivElement | null>(null);
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null);
  // APG menu-button behaviour (roving tabindex, arrows/typeahead, focus
  // return) shared with the composer menus. The format menu hangs off the
  // split button's chevron, not the primary "Export .xlsx" button.
  const exportMenu = useMenuKeyboard({
    open: exportOpen,
    containerRef: exportMenuRef,
    triggerRef: exportTriggerRef,
    onRequestOpen: () => setExportOpen(true),
    onRequestClose: () => setExportOpen(false),
  });
  const importInputRef = useRef<HTMLInputElement | null>(null);

  const activeSheet = sheets[Math.min(activeTabIdx, sheets.length - 1)] ?? sheets[0];
  const rows = activeSheet?.rows ?? EMPTY_ROWS;
  const colCount = Math.max(
    4,
    rows.reduce((max, row) => Math.max(max, row.length), 0),
  );

  const grid = useMemo<CellView[][]>(
    () => {
      const computedGrid = evaluateGrid(rows, colCount);
      return rows.map((row, r) =>
        Array.from({ length: colCount }, (_, c) => {
          const raw = row[c] ?? "";
          const computed = computedGrid[r]?.[c] ?? "";
          const isFormula = raw.startsWith("=");
          const isError = computed.startsWith("#");
          const isNumeric =
            computed.trim() !== "" && !isError && Number.isFinite(Number(computed));
          return { raw, computed, isFormula, isError, isNumeric };
        }),
      );
    },
    [rows, colCount],
  );

  // Auto-computed generous column widths: derive from header + cell text so
  // wide text (descriptions, events, notes) is no longer brutally truncated.
  // Minimum 115px, capped at 340px for very wide text columns.
  const colWidths = useMemo<number[]>(() => {
    return Array.from({ length: colCount }, (_, c) => {
      let maxLen = colIndexToLetter(c).length;
      for (const row of grid) {
        const len = (row[c]?.computed ?? "").length;
        if (len > maxLen) maxLen = len;
      }
      return Math.min(340, Math.max(115, Math.ceil(maxLen * 7.2) + 24));
    });
  }, [grid, colCount]);
  const gridMinWidth = useMemo(
    () => 40 + colWidths.reduce((sum, w) => sum + w, 0),
    [colWidths],
  );

  // True-export unthemed preview vs. themed Orbital Void palette.
  const isPaperPreview = previewMode !== "themed";
  const paperPalette = {
    cellBg: "#ffffff",
    gridLine: "#e2e8f0",
    headerBg: "#f1f5f9",
    headerText: "#475569",
    cellText: "#0f172a",
    activeRing: "#2563eb",
    selectedBg: "#eff6ff",
    headerRowBg: "#ffffff",
    formulaText: "#2563eb",
    errorText: "#dc2626",
    containerBg: "#ffffff",
  };
  const themedPalette = {
    cellBg: "var(--surface-solid)",
    gridLine: "#1c2440",
    headerBg: "var(--surface-2)",
    headerText: "var(--muted)",
    cellText: "#eaf1ff",
    activeRing: "var(--studio-sheet)",
    selectedBg: "color-mix(in srgb, var(--studio-sheet) 13%, var(--surface-solid))",
    headerRowBg: "var(--bg-elevated)",
    formulaText: "var(--studio-sheet)",
    errorText: "var(--danger)",
    containerBg: "var(--surface-solid)",
  };
  const palette = isPaperPreview ? paperPalette : themedPalette;

  const selectedView = grid[selected.r]?.[selected.c] ?? EMPTY_CELL;
  const selectedRefLabel = `${colIndexToLetter(selected.c)}${selected.r + 1}`;

  const numericScale = useMemo(() => {
    let min = Infinity;
    let max = -Infinity;
    for (const row of grid) {
      for (const cell of row) {
        if (!cell.isNumeric) continue;
        const n = Number(cell.computed);
        if (!Number.isFinite(n)) continue;
        if (n < min) min = n;
        if (n > max) max = n;
      }
    }
    if (!Number.isFinite(min)) return { min: 0, max: 0, maxAbs: 1 };
    return { min, max, maxAbs: Math.max(Math.abs(min), Math.abs(max), 1) };
  }, [grid]);

  const chartData = useMemo(() => {
    if (grid.length < 2 || colCount < 2) return { data: [] as Record<string, string | number | null>[], series: [] as { key: string; name: string }[] };
    const headers = (grid[0] ?? []).map((cell, idx) => {
      const trimmed = (cell.computed ?? "").trim();
      return trimmed !== "" ? trimmed : colIndexToLetter(idx);
    });
    const numericCols: { idx: number; key: string }[] = [];
    for (let c = 1; c < colCount; c += 1) {
      let hasNumeric = false;
      for (let r = 1; r < grid.length; r += 1) {
        if (grid[r]?.[c]?.isNumeric) {
          hasNumeric = true;
          break;
        }
      }
      if (hasNumeric) numericCols.push({ idx: c, key: `col${c}` });
    }
    const data: Record<string, string | number | null>[] = [];
    for (let r = 1; r < grid.length; r += 1) {
      const labelRaw = grid[r]?.[0]?.computed?.trim() ?? "";
      const entry: Record<string, string | number | null> = { label: labelRaw !== "" ? labelRaw : `Row ${r + 1}` };
      let hasAny = false;
      for (const { idx, key } of numericCols) {
        const cell = grid[r]?.[idx];
        const num = cell && cell.computed.trim() !== "" ? Number(cell.computed) : NaN;
        entry[key] = Number.isFinite(num) ? num : null;
        if (Number.isFinite(num)) hasAny = true;
      }
      if (numericCols.length === 0 || !hasAny) continue;
      data.push(entry);
    }
    return {
      data,
      series: numericCols.map((nc) => ({ key: nc.key, name: headers[nc.idx] ?? colIndexToLetter(nc.idx) })),
    };
  }, [grid, colCount]);

  const showToast = useCallback((next: { kind: "ok" | "error"; msg: string; detail?: string; path?: string }) => {
    setToast(next);
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    // Export toasts carry an action, so they stay long enough to be clicked.
    toastTimerRef.current = setTimeout(() => setToast(null), next.path ? 9000 : 3600);
  }, []);

  const revealInFolder = useCallback(
    async (path: string) => {
      const sep = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
      const folder = sep > 0 ? path.slice(0, sep) : path;
      try {
        await openPathInDefaultApp(folder);
      } catch (error) {
        showToast({
          kind: "error",
          msg: `Could not open folder: ${error instanceof Error ? error.message : String(error)}`,
        });
      }
    },
    [showToast],
  );

  const showExportToast = useCallback(
    (res: ExportResult, msg?: string) => {
      showToast({
        kind: "ok",
        msg: msg ?? `Exported ${exportFileName(res.path)}`,
        detail: res.path,
        path: res.path,
      });
    },
    [showToast],
  );

  /** Append one write to the chain; the chain keeps accepting writes after a failure. */
  const enqueueSave = useCallback(
    (artifactId: string, contentJson: string): Promise<void> => {
      const next: Promise<void> = saveChainRef.current.then(async () => {
        await saveArtifact(artifactId, { content_json: contentJson, save_version: false });
      });
      saveChainRef.current = next.catch(() => undefined);
      return next;
    },
    [saveArtifact],
  );

  const flushSave = useCallback(() => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const pending = pendingSheetsRef.current;
    if (!pending) return;
    pendingSheetsRef.current = null;
    const contentJson = JSON.stringify({ sheets: pending.sheets });
    const previousSynced = syncedJsonRef.current;
    syncedJsonRef.current = contentJson;
    setSaveState("saving");
    void enqueueSave(pending.artifactId, contentJson)
      .then(() => {
        if (activeArtifactRef.current === pending.artifactId) setSaveState("saved");
      })
      .catch((e: unknown) => {
        if (activeArtifactRef.current !== pending.artifactId) return;
        // The backend still holds the old workbook: keep the echo guard in sync
        // so a later store update cannot reload over the unsaved edits.
        syncedJsonRef.current = previousSynced;
        setSaveState("error");
        showToast({
          kind: "error",
          msg: `Could not save your latest edits: ${e instanceof Error ? e.message : String(e)}`,
        });
      });
  }, [enqueueSave, showToast]);

  const scheduleSave = useCallback(
    (nextSheets: SheetTab[]) => {
      pendingSheetsRef.current = { artifactId: artifact.id, sheets: nextSheets };
      // Nothing is in flight yet — the debounce window is not "saving".
      setSaveState("idle");
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => {
        saveTimerRef.current = null;
        flushSave();
      }, 550);
    },
    [artifact.id, flushSave],
  );

  useEffect(
    () => () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
      const pending = pendingSheetsRef.current;
      if (pending) {
        pendingSheetsRef.current = null;
        void enqueueSave(pending.artifactId, JSON.stringify({ sheets: pending.sheets })).catch(() => {});
      }
    },
    [enqueueSave],
  );

  const selectCell = useCallback((r: number, c: number) => {
    selectedRef.current = { r, c };
    setSelected({ r, c });
  }, []);

  const stopEditing = useCallback(() => {
    editingRef.current = null;
    setEditing(null);
    setDraft("");
  }, []);

  // Reload only when the workbook changes underneath us (agent/version restore),
  // never for the JSON echo of our own debounced save.
  useEffect(() => {
    const artifactSwitched = activeArtifactRef.current !== artifact.id;
    if (!artifactSwitched && artifact.content_json === syncedJsonRef.current) return;
    activeArtifactRef.current = artifact.id;
    syncedJsonRef.current = artifact.content_json;
    const stale = pendingSheetsRef.current;
    pendingSheetsRef.current = null;
    if (stale && stale.artifactId !== artifact.id) {
      void enqueueSave(stale.artifactId, JSON.stringify({ sheets: stale.sheets })).catch(() => {});
    }
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const wb = parseWorkbook(artifact.content_json);
    setSheets(wb.sheets);
    setActiveTabIdx(0);
    selectCell(0, 0);
    editingRef.current = null;
    setEditing(null);
    setDraft("");
    setUndoStack([]);
    setRedoStack([]);
    setSaveState("idle");
    setExportOpen(false);
    setRenaming(null);
  }, [artifact.content_json, artifact.id, enqueueSave, selectCell]);

  const commitSheets = useCallback(
    (nextSheets: SheetTab[], record = true) => {
      if (nextSheets === sheets) return;
      if (record) {
        setUndoStack((stack) => [...stack.slice(-(MAX_UNDO - 1)), sheets]);
        setRedoStack([]);
      }
      setSheets(nextSheets);
      scheduleSave(nextSheets);
    },
    [scheduleSave, sheets],
  );

  const resetSelectionToOrigin = useCallback(() => {
    selectCell(0, 0);
    stopEditing();
  }, [selectCell, stopEditing]);

  const writeCell = useCallback(
    (r: number, c: number, value: string, opts?: { appendRow?: boolean }) => {
      const sheet = sheets[activeTabIdx];
      if (!sheet) return;
      const current = sheet.rows[r]?.[c] ?? "";
      const appendRow = opts?.appendRow ?? false;
      if (current === value && !appendRow) return;

      const nextRows = sheet.rows.map((row) => [...row]);
      while (nextRows.length <= r) nextRows.push(new Array<string>(colCount).fill(""));
      while (nextRows[r].length <= c) nextRows[r].push("");
      nextRows[r][c] = value;
      if (appendRow) {
        const width = nextRows.reduce((max, row) => Math.max(max, row.length), colCount);
        nextRows.push(new Array<string>(width).fill(""));
      }
      const nextSheets = sheets.map((sh, idx) =>
        idx === activeTabIdx ? { ...sh, rows: nextRows } : sh,
      );
      commitSheets(nextSheets);
    },
    [activeTabIdx, colCount, commitSheets, sheets],
  );

  const startEditing = useCallback(
    (r: number, c: number, initial?: string, source: "grid" | "formula" = "grid") => {
      const raw = sheets[activeTabIdx]?.rows[r]?.[c] ?? "";
      editSourceRef.current = source;
      editingRef.current = { r, c };
      setEditing({ r, c });
      setDraft(initial ?? raw);
      selectCell(r, c);
      if (source === "grid") {
        // The editor mounts on the next commit; retry one frame if needed.
        const focusEditor = (tries: number) => {
          requestAnimationFrame(() => {
            const node = cellRefs.current.get(`${r}-${c}`)?.querySelector("input");
            if (!node) {
              if (tries > 0) focusEditor(tries - 1);
              return;
            }
            node.focus();
            if (initial === undefined) node.select();
          });
        };
        focusEditor(2);
      }
    },
    [activeTabIdx, selectCell, sheets],
  );

  const cancelEdit = useCallback(() => {
    stopEditing();
    gridRef.current?.focus({ preventScroll: true });
  }, [stopEditing]);

  const focusCell = useCallback((r: number, c: number) => {
    const attempt = (tries: number) => {
      requestAnimationFrame(() => {
        const node = cellRefs.current.get(`${r}-${c}`);
        if (node) {
          node.scrollIntoView({ block: "nearest", inline: "nearest" });
        } else if (tries > 0) {
          // Newly appended rows mount one frame later.
          attempt(tries - 1);
        }
      });
    };
    attempt(3);
  }, []);

  const moveTo = useCallback(
    (r: number, c: number, bounds?: { maxRow?: number; maxCol?: number }) => {
      const maxR = bounds?.maxRow ?? Math.max(0, rows.length - 1);
      const maxC = bounds?.maxCol ?? Math.max(0, colCount - 1);
      const nr = clamp(r, 0, maxR);
      const nc = clamp(c, 0, maxC);
      selectCell(nr, nc);
      focusCell(nr, nc);
    },
    [colCount, focusCell, rows.length, selectCell],
  );

  const commitEdit = useCallback(
    (move: "down" | "up" | "left" | "right" | null) => {
      const target = editingRef.current;
      if (!target) return;
      editingRef.current = null;
      const { r, c } = target;
      const value = draft;
      const existing = sheets[activeTabIdx]?.rows[r]?.[c] ?? "";
      const appendRow = move === "down" && r >= rows.length - 1;
      setEditing(null);
      setDraft("");
      if (value !== existing || appendRow) {
        writeCell(r, c, value, { appendRow });
      }
      if (move === "down") {
        moveTo(r + 1, c, { maxRow: appendRow ? r + 1 : undefined });
      } else if (move === "up") {
        moveTo(r - 1, c);
      } else if (move === "right") {
        moveTo(r, c + 1);
      } else if (move === "left") {
        moveTo(r, c - 1);
      }
      if (move) gridRef.current?.focus({ preventScroll: true });
    },
    [activeTabIdx, draft, moveTo, rows.length, sheets, writeCell],
  );

  const appendRowAt = useCallback(
    (r: number) => {
      const sheet = sheets[activeTabIdx];
      if (!sheet) return r;
      const width = Math.max(
        colCount,
        sheet.rows.reduce((max, row) => Math.max(max, row.length), 0),
      );
      const nextRows = [...sheet.rows.map((row) => [...row]), new Array<string>(width).fill("")];
      commitSheets(sheets.map((sh, idx) => (idx === activeTabIdx ? { ...sh, rows: nextRows } : sh)));
      return nextRows.length - 1;
    },
    [activeTabIdx, colCount, commitSheets, sheets],
  );

  const handleGridKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (editingRef.current) return;
    const { r, c } = selectedRef.current;
    const mod = event.ctrlKey || event.metaKey;

    if (mod && (event.key === "z" || event.key === "Z")) {
      event.preventDefault();
      if (event.shiftKey) handleRedo();
      else handleUndo();
      return;
    }
    if (mod && (event.key === "y" || event.key === "Y")) {
      event.preventDefault();
      handleRedo();
      return;
    }

    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        moveTo(r + 1, c);
        break;
      case "ArrowUp":
        event.preventDefault();
        moveTo(r - 1, c);
        break;
      case "ArrowRight":
        event.preventDefault();
        moveTo(r, c + 1);
        break;
      case "ArrowLeft":
        event.preventDefault();
        moveTo(r, c - 1);
        break;
      case "Tab":
        event.preventDefault();
        if (event.shiftKey) {
          if (c > 0) moveTo(r, c - 1);
          else if (r > 0) moveTo(r - 1, colCount - 1);
        } else if (c < colCount - 1) {
          moveTo(r, c + 1);
        } else if (r < rows.length - 1) {
          moveTo(r + 1, 0);
        } else {
          const appended = appendRowAt(r);
          moveTo(appended, 0, { maxRow: appended });
        }
        break;
      case "Enter":
        event.preventDefault();
        if (event.shiftKey) {
          moveTo(r - 1, c);
        } else if (r < rows.length - 1) {
          moveTo(r + 1, c);
        } else {
          const appended = appendRowAt(r);
          moveTo(appended, c, { maxRow: appended });
        }
        break;
      case "Home":
        event.preventDefault();
        moveTo(r, 0);
        break;
      case "End":
        event.preventDefault();
        moveTo(r, colCount - 1);
        break;
      case "F2":
        event.preventDefault();
        startEditing(r, c);
        break;
      case "Escape":
        event.preventDefault();
        cancelEdit();
        break;
      case "Delete":
      case "Backspace":
        event.preventDefault();
        writeCell(r, c, "");
        break;
      default:
        if (!mod && !event.altKey && event.key.length === 1) {
          event.preventDefault();
          startEditing(r, c, event.key);
        }
    }
  };

  const handleEditorKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    // Grid navigation listens on the table; an editor commit must not also
    // register as a move in that handler.
    if (event.key === "Enter" || event.key === "Tab" || event.key === "Escape") {
      event.stopPropagation();
    }
    if (event.key === "Enter") {
      event.preventDefault();
      commitEdit("down");
    } else if (event.key === "Tab") {
      event.preventDefault();
      commitEdit(event.shiftKey ? "left" : "right");
    } else if (event.key === "Escape") {
      event.preventDefault();
      cancelEdit();
    }
  };

  const handleFormulaChange = (value: string) => {
    if (!editingRef.current) {
      editSourceRef.current = "formula";
      editingRef.current = selectedRef.current;
      setEditing(selectedRef.current);
    }
    setDraft(value);
  };

  const handleAddRow = () => {
    const sheet = sheets[activeTabIdx];
    if (!sheet) return;
    const width = Math.max(
      colCount,
      sheet.rows.reduce((max, row) => Math.max(max, row.length), 0),
    );
    const nextRows = [...sheet.rows.map((row) => [...row]), new Array<string>(width).fill("")];
    commitSheets(sheets.map((sh, idx) => (idx === activeTabIdx ? { ...sh, rows: nextRows } : sh)));
    moveTo(nextRows.length - 1, 0, { maxRow: nextRows.length - 1 });
  };

  const handleAddColumn = () => {
    const sheet = sheets[activeTabIdx];
    if (!sheet) return;
    const width = Math.max(
      colCount,
      sheet.rows.reduce((max, row) => Math.max(max, row.length), 0),
    );
    const nextRows = sheet.rows.map((row) => {
      const next = [...row];
      while (next.length < width) next.push("");
      next.push("");
      return next;
    });
    commitSheets(sheets.map((sh, idx) => (idx === activeTabIdx ? { ...sh, rows: nextRows } : sh)));
    moveTo(0, width, { maxCol: width });
  };

  const handleInsertSum = () => {
    const { r, c } = selected;
    if (r === 0) return;
    const col = colIndexToLetter(c);
    writeCell(r, c, `=SUM(${col}1:${col}${r})`);
  };

  const handleAddSheet = () => {
    let nextNumber = sheets.length + 1;
    const used = new Set(sheets.map((sheet) => sheet.name));
    while (used.has(`Sheet ${nextNumber}`)) nextNumber += 1;
    const nextSheets: SheetTab[] = [
      ...sheets,
      {
        name: `Sheet ${nextNumber}`,
        rows: [
          ["Column A", "Column B", "Column C", "Column D"],
          ["", "", "", ""],
          ["", "", "", ""],
        ],
      },
    ];
    commitSheets(nextSheets);
    setActiveTabIdx(nextSheets.length - 1);
    stopEditing();
    selectCell(0, 0);
  };

  const handleImportFile = useCallback(
    async (file: File) => {
      try {
        const text = await file.text();
        const delimiter = detectDelimiter(text, file.name);
        const parsed = parseDelimitedText(text, delimiter);
        if (parsed.length === 0) {
          showToast({ kind: "error", msg: "Import failed: file is empty" });
          return;
        }
        const baseName = file.name.replace(/\.[^.]+$/, "").trim() || "Imported";
        const used = new Set(sheets.map((sheet) => sheet.name));
        let sheetName = baseName;
        let suffix = 2;
        while (used.has(sheetName)) {
          sheetName = `${baseName} ${suffix}`;
          suffix += 1;
        }
        const nextSheets: SheetTab[] = [...sheets, { name: sheetName, rows: parsed }];
        commitSheets(nextSheets);
        setActiveTabIdx(nextSheets.length - 1);
        stopEditing();
        selectCell(0, 0);
        showToast({ kind: "ok", msg: `Imported ${sheetName} · ${parsed.length} rows` });
      } catch (error) {
        showToast({
          kind: "error",
          msg: `Import failed: ${error instanceof Error ? error.message : String(error)}`,
        });
      }
    },
    [commitSheets, sheets, selectCell, showToast, stopEditing],
  );

  const handleUndo = () => {
    if (undoStack.length === 0) return;
    const previous = undoStack[undoStack.length - 1];
    setUndoStack(undoStack.slice(0, -1));
    setRedoStack([...redoStack, sheets]);
    setSheets(previous);
    scheduleSave(previous);
    stopEditing();
    selectCell(
      clamp(selectedRef.current.r, 0, Math.max(0, (previous[activeTabIdx]?.rows.length ?? 1) - 1)),
      selectedRef.current.c,
    );
  };

  const handleRedo = () => {
    if (redoStack.length === 0) return;
    const next = redoStack[redoStack.length - 1];
    setRedoStack(redoStack.slice(0, -1));
    setUndoStack([...undoStack, sheets]);
    setSheets(next);
    scheduleSave(next);
    stopEditing();
  };

  const persistNow = useCallback(
    async (nextSheets: SheetTab[]): Promise<boolean> => {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const pending = pendingSheetsRef.current;
      pendingSheetsRef.current = null;
      const latest = pending && pending.artifactId === artifact.id ? pending.sheets : nextSheets;
      const contentJson = JSON.stringify({ sheets: latest });
      // Unconditional: the export below re-reads the persisted row, so even an
      // identical payload must be flushed to be certain the DB matches.
      const previousSynced = syncedJsonRef.current;
      syncedJsonRef.current = contentJson;
      setSaveState("saving");
      // Queued behind every write already in flight, so this newer payload is
      // the one that survives in the DB.
      try {
        await enqueueSave(artifact.id, contentJson);
        setSaveState("saved");
        return true;
      } catch (e) {
        syncedJsonRef.current = previousSynced;
        setSaveState("error");
        showToast({
          kind: "error",
          msg: `Could not save your latest edits: ${e instanceof Error ? e.message : String(e)}`,
        });
        return false;
      }
    },
    [artifact.id, enqueueSave, showToast],
  );

  const handleExport = async (format: ExportFormat) => {
    try {
      // An in-flight cell edit must land before the workbook is serialized.
      if (editingRef.current) commitEdit(null);
      // Exports read persisted JSON on the Rust side, so flush edits first and
      // refuse to export stale content when that flush fails.
      const saved = await persistNow(sheets);
      if (!saved) {
        showToast({
          kind: "error",
          msg: "Export cancelled — could not save your latest edits",
        });
        return;
      }
      const res = await exportCurrentArtifact(format);
      if (res) {
        showExportToast(
          res,
          `Exported ${exportFileName(res.path)} · ${Math.max(1, Math.round(res.bytes_written / 1024))} KB`,
        );
      }
    } catch (error) {
      showToast({
        kind: "error",
        msg: `Export failed: ${error instanceof Error ? error.message : String(error)}`,
      });
    }
  };

  const handleOpenInExcel = async () => {
    try {
      if (editingRef.current) commitEdit(null);
      const saved = await persistNow(sheets);
      if (!saved) {
        showToast({
          kind: "error",
          msg: "Open in Excel cancelled — could not save your latest edits",
        });
        return;
      }
      if (typeof exportAndOpenCurrentArtifact === "function") {
        const res = await exportAndOpenCurrentArtifact("xlsx");
        if (res) {
          showExportToast(
            res,
            `Opened ${exportFileName(res.path)} in Excel · ${Math.max(1, Math.round((res.bytes_written ?? 0) / 1024))} KB`,
          );
        } else {
          showToast({ kind: "ok", msg: "Opened in Excel" });
        }
      } else {
        const res = await exportCurrentArtifact("xlsx");
        if (res) {
          showExportToast(
            res,
            `Exported ${exportFileName(res.path)} · ${Math.max(1, Math.round(res.bytes_written / 1024))} KB — open it in Excel`,
          );
        }
      }
    } catch (error) {
      showToast({
        kind: "error",
        msg: `Open failed: ${error instanceof Error ? error.message : String(error)}`,
      });
    }
  };

  const startRename = (idx: number) => {
    setRenaming(idx);
    setRenameDraft(sheets[idx]?.name ?? "");
  };

  const commitRename = (idx: number) => {
    const name = renameDraft.trim();
    setRenaming(null);
    if (!name || name === sheets[idx]?.name) return;
    commitSheets(sheets.map((sh, i) => (i === idx ? { ...sh, name } : sh)));
  };

  const setActiveTab = (idx: number) => {
    setActiveTabIdx(idx);
    resetSelectionToOrigin();
  };

  const rowCount = rows.length;
  const cellsFilled = useMemo(() => countFilledCells(grid), [grid]);

  return (
    <section
      aria-label={`Sheets Studio — ${artifact.title}`}
      data-testid="sheets-studio"
      data-preview-mode={previewMode}
      className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg-elevated)" }}
    >
      {/* Clean 1-row Studio Header */}
      <header
        className="flex h-[48px] shrink-0 items-center justify-between gap-[10px] px-[14px]"
        style={{
          backgroundColor: "var(--surface)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <div className="flex min-w-0 items-center gap-[10px]">
          <span
            aria-hidden="true"
            className="flex h-[28px] w-[28px] shrink-0 items-center justify-center rounded-[8px]"
            style={{
              backgroundColor: "color-mix(in srgb, var(--studio-sheet) 14%, transparent)",
              border: "1px solid color-mix(in srgb, var(--studio-sheet) 32%, transparent)",
            }}
          >
            <Table2
              className="h-[15px] w-[15px] shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--studio-sheet)" }}
              aria-hidden="true"
            />
          </span>
          <span
            className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap text-[14px] leading-[20px] font-semibold"
            style={{ color: "var(--ink)" }}
          >
            {artifact.title}
          </span>
          <span
            className="font-mono-code hidden shrink-0 text-[10px] leading-[14px] font-semibold tracking-[0.16em] uppercase sm:inline"
            style={{ color: "var(--studio-sheet)" }}
          >
            Sheets
          </span>
          {saveState !== "idle" && (
            <span
              className="font-mono-code flex shrink-0 items-center gap-[5px] text-[10px] leading-[14px] tracking-[0.08em] whitespace-nowrap"
              style={{
                color:
                  saveState === "saved"
                    ? "var(--presence-mint)"
                    : saveState === "error"
                      ? "var(--danger)"
                      : "var(--muted)",
              }}
              aria-live="polite"
            >
              <span
                aria-hidden="true"
                className="h-[5px] w-[5px] shrink-0 rounded-full"
                style={{
                  backgroundColor:
                    saveState === "saved"
                      ? "var(--presence-mint)"
                      : saveState === "error"
                        ? "var(--danger)"
                        : "var(--presence)",
                }}
              />
              {saveState === "saved" ? "saved" : saveState === "error" ? "save failed" : "saving"}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-[6px]">
          <button
            type="button"
            onClick={() => void handleOpenInExcel()}
            aria-label="Open in Excel"
            data-testid="open-in-excel-btn"
            className="kt-btn-primary flex h-[30px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] whitespace-nowrap"
          >
            <ExternalLink className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
            <span>Open in Excel</span>
          </button>
          <div ref={exportMenuRef} className="relative flex items-center" onBlur={exportMenu.onWrapperBlur}>
            <button
              type="button"
              onClick={() => void handleExport("xlsx")}
              aria-label="Export Excel workbook"
              data-testid="export-xlsx-btn"
              className="kt-btn-secondary flex h-[30px] items-center gap-[6px] rounded-l-[6px] rounded-r-none px-[10px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>Export .xlsx</span>
            </button>
            <button
              type="button"
              ref={exportTriggerRef}
              onClick={exportMenu.onTriggerClick}
              onKeyDown={exportMenu.onTriggerKeyDown}
              aria-label="Choose export format"
              aria-haspopup="menu"
              aria-expanded={exportOpen}
              aria-controls="sheets-export-menu"
              className="kt-btn-secondary flex h-[30px] w-[24px] items-center justify-center rounded-l-none rounded-r-[6px]"
              style={{ border: "1px solid var(--border-strong)", borderLeft: "none" }}
            >
              <ChevronDown className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
            </button>

            {exportOpen && (
              <div
                id="sheets-export-menu"
                role="menu"
                aria-label="Export formats"
                onKeyDown={exportMenu.onMenuKeyDown}
                className="absolute top-[32px] right-0 z-50 w-[228px] rounded-[6px] p-[4px]"
                style={{
                  backgroundColor: "var(--surface-solid)",
                  border: "1px solid var(--border-strong)",
                  boxShadow: "var(--shadow-floating)",
                }}
              >
                <div
                  className="font-mono-code px-[8px] py-[4px] text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                  style={{ color: "var(--muted)" }}
                >
                  Export workbook
                </div>
                <button
                  {...exportMenu.getItemProps(0)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setExportOpen(false);
                    void handleExport("xlsx");
                  }}
                  className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex items-center gap-[8px]">
                    <FileSpreadsheet
                      className="h-[14px] w-[14px]"
                      strokeWidth={1.75}
                      style={{ color: "var(--studio-sheet)" }}
                      aria-hidden="true"
                    />
                    <span>Excel workbook</span>
                  </span>
                  <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                    .xlsx
                  </span>
                </button>
                <button
                  {...exportMenu.getItemProps(1)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setExportOpen(false);
                    void handleExport("csv");
                  }}
                  className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex items-center gap-[8px]">
                    <FileSpreadsheet
                      className="h-[14px] w-[14px]"
                      strokeWidth={1.75}
                      style={{ color: "var(--ink-secondary)" }}
                      aria-hidden="true"
                    />
                    <span>CSV values</span>
                  </span>
                  <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                    .csv
                  </span>
                </button>
              </div>
            )}
          </div>

          <span
            className="mx-[4px] h-[16px] w-px"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />

          <button
            type="button"
            onClick={onToggleFullscreen}
            aria-label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"}
            title={fullscreen ? "Exit fullscreen" : "Fullscreen"}
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            {fullscreen ? (
              <Minimize2 className="h-4 w-4" strokeWidth={1.75} />
            ) : (
              <Maximize2 className="h-4 w-4" strokeWidth={1.75} />
            )}
          </button>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close studio pane"
            title="Close"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
      </header>

      {/* Lighter Grid Ribbon — soft grouping, generous padding */}
      <div
        role="toolbar"
        aria-label="Sheet formatting toolbar"
        className="flex h-[40px] shrink-0 items-center justify-between gap-[8px] px-[14px]"
        style={
          isPaperPreview
            ? ({
                backgroundColor: "#f8fafc",
                borderBottom: "1px solid #e2e8f0",
                "--ink-secondary": "#475569",
                "--muted": "#64748b",
                "--surface-hover": "#e2e8f0",
                "--surface-2": "#e2e8f0",
                "--border": "#e2e8f0",
              } as React.CSSProperties)
            : {
                backgroundColor: "var(--surface)",
                borderBottom: "1px solid var(--border)",
              }
        }
      >
        <div className="flex min-w-0 items-center gap-[2px]">
          <button
            type="button"
            onClick={handleUndo}
            disabled={undoStack.length === 0}
            aria-label="Undo"
            title="Undo (Ctrl+Z)"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Undo2 className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={handleRedo}
            disabled={redoStack.length === 0}
            aria-label="Redo"
            title="Redo (Ctrl+Shift+Z)"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Redo2 className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>

          <span
            className="mx-[4px] h-[14px] w-px shrink-0"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />

          <button
            type="button"
            onClick={handleAddRow}
            aria-label="Append row"
            title="Append row"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Rows3 className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={handleAddColumn}
            aria-label="Append column"
            title="Append column"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Columns3 className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={handleInsertSum}
            disabled={selected.r === 0}
            aria-label="Insert sum of the cells above"
            title="Insert =SUM() of the cells above"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Sigma className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => writeCell(selected.r, selected.c, "")}
            disabled={selectedView.raw === ""}
            aria-label="Clear selected cell"
            title="Clear cell (Delete)"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Eraser className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>

          <span
            className="mx-[4px] h-[14px] w-px shrink-0"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />

          <button
            type="button"
            onClick={() => importInputRef.current?.click()}
            aria-label="Import CSV or TSV"
            title="Import CSV / TSV"
            data-testid="import-csv-btn"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
          >
            <Upload className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <input
            ref={importInputRef}
            type="file"
            accept=".csv,.tsv,.txt"
            data-testid="import-csv-input"
            className="hidden"
            aria-hidden="true"
            tabIndex={-1}
            onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (file) void handleImportFile(file);
            }}
          />
          <button
            type="button"
            onClick={() => setChartOpen((open) => !open)}
            aria-label="Toggle inline chart"
            aria-pressed={chartOpen}
            title="Toggle inline chart"
            data-testid="chart-toggle-btn"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
            style={
              chartOpen
                ? { backgroundColor: "color-mix(in srgb, var(--studio-sheet) 16%, transparent)", color: "var(--studio-sheet)" }
                : undefined
            }
          >
            <TrendingUp className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => setConditionalFormatting((on) => !on)}
            aria-label="Toggle conditional formatting"
            aria-pressed={conditionalFormatting}
            title="Conditional formatting: mint = positive, rose = negative"
            data-testid="conditional-format-toggle"
            className="kt-btn-icon flex h-[26px] w-[26px] shrink-0 items-center justify-center"
            style={
              conditionalFormatting
                ? { backgroundColor: "color-mix(in srgb, var(--studio-sheet) 16%, transparent)", color: "var(--studio-sheet)" }
                : undefined
            }
          >
            <Palette className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
        </div>

        <div
          className="font-mono-code tabular-nums hidden shrink-0 items-center gap-[6px] text-[10.5px] leading-[16px] tracking-[0.04em] whitespace-nowrap sm:flex"
          style={{ color: "var(--muted)" }}
        >
          <span>{colCount} cols</span>
          <span aria-hidden="true">·</span>
          <span>{rowCount} rows</span>
          <span aria-hidden="true">·</span>
          <span style={{ color: "var(--studio-sheet)" }}>{cellsFilled} filled</span>
        </div>
      </div>

      {/* Cleaner Formula Bar — A1 name box + fx pill with clear hierarchy */}
      <div
        className="flex h-[40px] shrink-0 items-center gap-[10px] px-[14px]"
        style={
          isPaperPreview
            ? { backgroundColor: "#ffffff", borderBottom: "1px solid #e2e8f0" }
            : {
                backgroundColor: "var(--surface)",
                borderBottom: "1px solid var(--border)",
              }
        }
      >
        <span
          className="font-mono-code tabular-nums flex h-[26px] w-[56px] shrink-0 items-center justify-center rounded-[6px] text-[12px] leading-[16px] font-semibold"
          style={
            isPaperPreview
              ? {
                  color: "#0f172a",
                  backgroundColor: "#f1f5f9",
                  border: "1px solid #e2e8f0",
                }
              : {
                  color: "var(--studio-sheet)",
                  backgroundColor: "color-mix(in srgb, var(--studio-sheet) 12%, transparent)",
                  border: "1px solid color-mix(in srgb, var(--studio-sheet) 38%, transparent)",
                }
          }
          aria-live="polite"
        >
          {selectedRefLabel}
        </span>
        <span
          className="h-[16px] w-px shrink-0"
          style={{ backgroundColor: isPaperPreview ? "#e2e8f0" : "var(--border)" }}
          aria-hidden="true"
        />
        <span
          className="font-mono-code shrink-0 text-[12px] leading-[16px] italic"
          style={{ color: isPaperPreview ? "#64748b" : "var(--muted)" }}
          aria-hidden="true"
        >
          fx
        </span>
        <div
          className="flex h-[26px] min-w-0 flex-1 items-center rounded-[6px] px-[8px] transition-colors duration-150"
          style={{
            backgroundColor: isPaperPreview ? "#f8fafc" : "var(--surface-solid)",
            border: isPaperPreview ? "1px solid #e2e8f0" : "1px solid var(--border)",
          }}
        >
          <input
            ref={formulaRef}
            type="text"
            value={editing ? draft : selectedView.raw}
            onChange={(event) => handleFormulaChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                commitEdit("down");
              } else if (event.key === "Tab") {
                event.preventDefault();
                commitEdit(event.shiftKey ? "left" : "right");
              } else if (event.key === "Escape") {
                event.preventDefault();
                cancelEdit();
              }
            }}
            onBlur={() => {
              if (editingRef.current) commitEdit(null);
            }}
            aria-label="Formula bar"
            placeholder="Enter a value or formula, e.g. =SUM(B2:B6)"
            spellCheck={false}
            autoComplete="off"
            className="font-mono-code tabular-nums h-full w-full min-w-0 border-0 bg-transparent px-[2px] text-[13px] leading-[20px] focus:outline-none focus-visible:outline-none"
            style={{
              color: isPaperPreview ? "#0f172a" : "var(--ink)",
              caretColor: palette.activeRing,
            }}
          />
        </div>
      </div>

      {chartOpen && (
        <div
          data-testid="inline-chart-panel"
          aria-label="Inline chart"
          className="shrink-0 px-[12px] pt-[10px] pb-[10px]"
          style={{
            backgroundColor: "var(--surface)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-[8px]">
            <span
              className="font-mono-code text-[10px] leading-[14px] font-semibold tracking-[0.16em] uppercase"
              style={{ color: "var(--studio-sheet)" }}
            >
              Inline chart
            </span>
            <div className="flex shrink-0 items-center gap-[4px]" role="group" aria-label="Chart type">
              {(["bar", "line", "area"] as ChartKind[]).map((kind) => (
                <button
                  key={kind}
                  type="button"
                  onClick={() => setChartType(kind)}
                  aria-pressed={chartType === kind}
                  data-testid={`chart-type-${kind}`}
                  className={`kt-transition h-[24px] rounded-[4px] px-[8px] text-[11px] leading-[16px] font-medium capitalize ${
                    chartType === kind
                      ? "text-[var(--ink)]"
                      : "text-[var(--ink-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
                  }`}
                  style={
                    chartType === kind
                      ? {
                          backgroundColor: "color-mix(in srgb, var(--studio-sheet) 16%, transparent)",
                          border: "1px solid color-mix(in srgb, var(--studio-sheet) 38%, transparent)",
                          color: "var(--studio-sheet)",
                        }
                      : { border: "1px solid transparent" }
                  }
                >
                  {kind}
                </button>
              ))}
              <button
                type="button"
                onClick={() => setChartOpen(false)}
                aria-label="Close inline chart"
                className="kt-btn-icon flex h-[24px] w-[24px] items-center justify-center"
              >
                <X className="h-3 w-3" strokeWidth={2} />
              </button>
            </div>
          </div>
          <div className="mt-[6px] h-[200px] w-full">
            {chartData.data.length === 0 || chartData.series.length === 0 ? (
              <div
                className="flex h-full items-center justify-center text-[12px] leading-[18px]"
                style={{ color: "var(--muted)" }}
              >
                Add a label column and at least one numeric column to plot.
              </div>
            ) : (
              <ResponsiveContainer width="100%" height="100%">
                {chartType === "bar" ? (
                  <BarChart data={chartData.data} margin={{ top: 8, right: 12, bottom: 0, left: 0 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis dataKey="label" tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} />
                    <YAxis tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} width={44} />
                    <Tooltip contentStyle={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", borderRadius: 6, color: "var(--ink)", fontSize: 12 }} />
                    <Legend wrapperStyle={{ fontSize: 11, color: "var(--ink-secondary)" }} />
                    {chartData.series.map((s, i) => (
                      <Bar key={s.key} dataKey={s.key} name={s.name} fill={CHART_COLORS[i % CHART_COLORS.length]} radius={[4, 4, 0, 0]} />
                    ))}
                  </BarChart>
                ) : chartType === "line" ? (
                  <RechartLineChart data={chartData.data} margin={{ top: 8, right: 12, bottom: 0, left: 0 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis dataKey="label" tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} />
                    <YAxis tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} width={44} />
                    <Tooltip contentStyle={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", borderRadius: 6, color: "var(--ink)", fontSize: 12 }} />
                    <Legend wrapperStyle={{ fontSize: 11, color: "var(--ink-secondary)" }} />
                    {chartData.series.map((s, i) => (
                      <Line key={s.key} dataKey={s.key} name={s.name} stroke={CHART_COLORS[i % CHART_COLORS.length]} strokeWidth={2} dot={{ r: 3 }} />
                    ))}
                  </RechartLineChart>
                ) : (
                  <RechartAreaChart data={chartData.data} margin={{ top: 8, right: 12, bottom: 0, left: 0 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis dataKey="label" tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} />
                    <YAxis tick={{ fill: "var(--muted)", fontSize: 11 }} tickLine={false} axisLine={{ stroke: "var(--border)" }} width={44} />
                    <Tooltip contentStyle={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", borderRadius: 6, color: "var(--ink)", fontSize: 12 }} />
                    <Legend wrapperStyle={{ fontSize: 11, color: "var(--ink-secondary)" }} />
                    {chartData.series.map((s, i) => (
                      <Area key={s.key} dataKey={s.key} name={s.name} stroke={CHART_COLORS[i % CHART_COLORS.length]} fill={CHART_COLORS[i % CHART_COLORS.length]} fillOpacity={0.3} strokeWidth={2} />
                    ))}
                  </RechartAreaChart>
                )}
              </ResponsiveContainer>
            )}
          </div>
        </div>
      )}

      {/* Spreadsheet Grid — auto-width columns, sticky coordinates */}
      <div
        className="relative min-h-0 flex-1 overflow-auto"
        data-preview-mode={previewMode}
        data-grid-focused={gridAreaFocused ? "true" : undefined}
        onFocus={() => setGridAreaFocused(true)}
        onBlur={(event) => {
          const next = event.relatedTarget as Node | null;
          if (!next || !event.currentTarget.contains(next)) setGridAreaFocused(false);
        }}
        style={{
          backgroundColor: palette.containerBg,
          // Focus frame for the grid viewport: the selected cell already has
          // its own inset ring, so without this a focused and a blurred grid
          // look identical to keyboard users. An inset outline (rather than a
          // box-shadow) paints above scrolled cells and the sticky header.
          outline: gridAreaFocused ? "2px solid var(--focus-ring)" : undefined,
          outlineOffset: gridAreaFocused ? "-2px" : undefined,
        }}
      >
        <AgentCursorOverlay
          active={
            agentActivity.active &&
            (agentActivity.targetKind === "sheet" || agentActivity.targetKind === null)
          }
          label={agentActivity.label || "Updating spreadsheet…"}
        />
        <table
          ref={gridRef}
          tabIndex={0}
          role="grid"
          aria-label={`${activeSheet?.name ?? "Sheet"} cells. Arrow keys, Tab and Enter move. Type to edit, F2 edits in the formula bar.`}
          aria-rowcount={rowCount}
          aria-colcount={colCount}
          aria-activedescendant={`sheet-cell-${selected.r}-${selected.c}`}
          onKeyDown={handleGridKeyDown}
          data-preview-mode={previewMode}
          className="w-full border-separate border-spacing-0 text-[13px] leading-[18px] focus:outline-none focus-visible:outline-none"
          style={{ minWidth: gridMinWidth }}
        >
          <thead className="sticky top-0 z-20">
            <tr>
              <th
                scope="col"
                className="font-mono-code sticky left-0 z-30 h-[32px] w-[40px] min-w-[40px] px-[4px] text-center text-[10.5px] leading-[16px] font-medium tracking-[0.04em]"
                style={{
                  backgroundColor: palette.headerBg,
                  borderRight: `1px solid ${palette.gridLine}`,
                  borderBottom: `1px solid ${palette.gridLine}`,
                  color: palette.headerText,
                }}
              >
                #
              </th>
              {Array.from({ length: colCount }).map((_, c) => {
                const isColActive = selected.c === c;
                return (
                  <th
                    key={c}
                    scope="col"
                    className="font-mono-code h-[32px] px-[8px] text-center text-[10.5px] leading-[16px] font-medium tracking-[0.04em]"
                    style={{
                      width: colWidths[c],
                      minWidth: colWidths[c],
                      backgroundColor: isColActive
                        ? palette.selectedBg
                        : palette.headerBg,
                      borderRight: `1px solid ${palette.gridLine}`,
                      borderBottom: `1px solid ${palette.gridLine}`,
                      color: isColActive ? palette.activeRing : palette.headerText,
                    }}
                  >
                    {colIndexToLetter(c)}
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {rows.map((_row, r) => {
              const isRowActive = selected.r === r;
              return (
                <tr key={r}>
                  <th
                    scope="row"
                    className="font-mono-code tabular-nums sticky left-0 z-10 h-[32px] w-[40px] min-w-[40px] px-[4px] text-center text-[10.5px] leading-[16px] font-normal"
                    style={{
                      backgroundColor: isRowActive ? palette.selectedBg : palette.headerBg,
                      borderRight: `1px solid ${palette.gridLine}`,
                      borderBottom: `1px solid ${palette.gridLine}`,
                      color: isRowActive ? palette.activeRing : palette.headerText,
                    }}
                  >
                    {r + 1}
                  </th>
                  {Array.from({ length: colCount }).map((_, c) => {
                    const view = grid[r]?.[c] ?? EMPTY_CELL;
                    const isSelected = selected.r === r && selected.c === c;
                    const isEditing = editing?.r === r && editing?.c === c;
                    const isHeaderRow = r === 0;
                    const cellRef = `${colIndexToLetter(c)}${r + 1}`;
                    const cfBackground =
                      conditionalFormatting && !isHeaderRow && view.isNumeric
                        ? isPaperPreview
                          ? (() => {
                              const n = Number(view.computed);
                              const ratio =
                                numericScale.maxAbs > 0
                                  ? Math.min(1, Math.abs(n) / numericScale.maxAbs)
                                  : 0;
                              const alpha = (0.08 + 0.2 * ratio).toFixed(3);
                              return n > 0
                                ? `rgba(16, 185, 129, ${alpha})`
                                : n < 0
                                  ? `rgba(239, 68, 68, ${alpha})`
                                  : "transparent";
                            })()
                          : conditionalCellBackground(Number(view.computed), numericScale.maxAbs)
                        : null;
                    return (
                      <td
                        key={c}
                        ref={(node) => {
                          if (node) cellRefs.current.set(`${r}-${c}`, node);
                          else cellRefs.current.delete(`${r}-${c}`);
                        }}
                        role="gridcell"
                        id={`sheet-cell-${r}-${c}`}
                        aria-selected={isSelected}
                        aria-label={`${cellRef}${view.computed ? `, ${view.computed}` : ", empty"}`}
                        title={
                          view.isError
                            ? `Formula error: ${view.computed}`
                            : view.isFormula
                              ? view.raw
                              : undefined
                        }
                        onClick={() => {
                          // An open grid editor commits through its own blur before
                          // this runs, so the click simply moves the selection.
                          selectCell(r, c);
                          gridRef.current?.focus({ preventScroll: true });
                        }}
                        onDoubleClick={() => startEditing(r, c)}
                        className="relative h-[32px] cursor-cell px-[8px] align-middle"
                        style={{
                          width: colWidths[c],
                          minWidth: colWidths[c],
                          backgroundColor: isSelected
                            ? palette.selectedBg
                            : isHeaderRow
                              ? palette.headerRowBg
                              : cfBackground ?? palette.cellBg,
                          borderRight: `1px solid ${palette.gridLine}`,
                          borderBottom: `1px solid ${palette.gridLine}`,
                          boxShadow: isSelected ? `inset 0 0 0 2px ${palette.activeRing}` : "none",
                          color: view.isError
                            ? palette.errorText
                            : view.isFormula
                              ? palette.formulaText
                              : palette.cellText,
                          fontWeight: isHeaderRow || view.isFormula ? 600 : 400,
                        }}
                      >
                        {isEditing ? (
                          <input
                            type="text"
                            value={draft}
                            autoFocus={editSourceRef.current === "grid"}
                            onChange={(event) => setDraft(event.target.value)}
                            onFocus={(event) => {
                              if (editSourceRef.current === "grid" && draft === view.raw) {
                                event.currentTarget.select();
                              }
                            }}
                            onKeyDown={handleEditorKeyDown}
                            onBlur={() => {
                              if (editingRef.current) commitEdit(null);
                            }}
                            onMouseDown={(event) => event.stopPropagation()}
                            onClick={(event) => event.stopPropagation()}
                            onDoubleClick={(event) => event.stopPropagation()}
                            spellCheck={false}
                            autoComplete="off"
                            aria-label={`Edit ${cellRef}`}
                            className="font-mono-code tabular-nums absolute inset-0 h-full w-full border-0 px-[7px] text-[13px] leading-[20px] focus:outline-none focus-visible:outline-none"
                            style={{
                              backgroundColor: isSelected ? palette.selectedBg : palette.cellBg,
                              color: palette.cellText,
                              caretColor: palette.activeRing,
                              boxShadow: `inset 0 0 0 2px ${palette.activeRing}`,
                            }}
                          />
                        ) : (
                          <span
                            className={`block truncate ${
                              view.isNumeric && !isHeaderRow ? "tabular-nums text-right" : "text-left"
                            }`}
                          >
                            {view.computed}
                          </span>
                        )}
                        {isSelected && !isEditing && (
                          <span
                            aria-hidden="true"
                            className="pointer-events-none absolute right-0 bottom-0 h-[5px] w-[5px]"
                            style={{ backgroundColor: palette.activeRing }}
                          />
                        )}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {/* Bottom 36px Sheet Tab Bar */}
      <footer
        className="flex h-[36px] shrink-0 items-center justify-between gap-[8px] px-[12px]"
        style={{
          backgroundColor: "var(--surface)",
          borderTop: "1px solid var(--border)",
        }}
      >
        <div className="flex min-w-0 items-center gap-[2px] overflow-x-auto">
          {sheets.map((sheet, idx) => {
            const active = idx === activeTabIdx;
            if (renaming === idx) {
              return (
                <input
                  key={`rename-${idx}`}
                  autoFocus
                  value={renameDraft}
                  onChange={(event) => setRenameDraft(event.target.value)}
                  onBlur={() => {
                    if (cancelRenameRef.current) {
                      cancelRenameRef.current = false;
                      setRenaming(null);
                      return;
                    }
                    commitRename(idx);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      event.currentTarget.blur();
                    } else if (event.key === "Escape") {
                      event.preventDefault();
                      cancelRenameRef.current = true;
                      event.currentTarget.blur();
                    }
                  }}
                  aria-label="Sheet name"
                  spellCheck={false}
                  className="font-mono-code h-[24px] w-[124px] shrink-0 rounded-[4px] px-[6px] text-[12px] leading-[16px] focus:outline-none focus-visible:outline-none"
                  style={{
                    color: "var(--ink)",
                    backgroundColor: "var(--surface-2)",
                    border: "1px solid var(--studio-sheet)",
                  }}
                />
              );
            }
            return (
              <button
                key={`${sheet.name}-${idx}`}
                type="button"
                onClick={() => setActiveTab(idx)}
                onDoubleClick={() => startRename(idx)}
                aria-pressed={active}
                title={`${sheet.name} — double-click to rename`}
                className={`kt-transition relative flex h-[28px] shrink-0 items-center rounded-[4px] px-[10px] text-[12px] leading-[16px] font-medium ${
                  active
                    ? "text-[var(--ink)]"
                    : "text-[var(--ink-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
                }`}
              >
                <span className="max-w-[160px] truncate">{sheet.name}</span>
                {active && (
                  <span
                    className="absolute right-[6px] bottom-0 left-[6px] h-[2px] rounded-full"
                    style={{ backgroundColor: "var(--studio-sheet)" }}
                    aria-hidden="true"
                  />
                )}
              </button>
            );
          })}
          <button
            type="button"
            onClick={handleAddSheet}
            aria-label="Add sheet tab"
            title="Add sheet"
            className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
          >
            <Plus className="h-[14px] w-[14px]" strokeWidth={1.75} />
          </button>
        </div>

        <div className="flex shrink-0 items-center gap-[10px]">
          <span
            className="font-mono-code tabular-nums hidden text-[10.5px] leading-[16px] whitespace-nowrap sm:inline"
            style={{ color: "var(--muted)" }}
          >
            {selectedRefLabel} · {rowCount}×{colCount}
          </span>
          <button
            type="button"
            onClick={handleAddRow}
            className="kt-btn-secondary flex h-[26px] shrink-0 items-center gap-[4px] px-[8px] text-[12px] leading-[16px] font-medium"
            style={{ border: "1px solid var(--border)" }}
          >
            <Plus className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Add row</span>
          </button>
        </div>
      </footer>

      {toast && (
        <div
          role="status"
          aria-live="polite"
          className="absolute right-[16px] bottom-[44px] z-40 flex max-w-[380px] items-start gap-[8px] rounded-[8px] px-[12px] py-[9px]"
          style={{
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
          }}
        >
          {toast.kind === "ok" ? (
            <Check
              className="mt-[1px] h-[14px] w-[14px] shrink-0"
              strokeWidth={2}
              style={{ color: "var(--presence-mint)" }}
              aria-hidden="true"
            />
          ) : (
            <span
              className="font-mono-code mt-[1px] shrink-0 text-[12px] leading-[16px] font-semibold"
              style={{ color: "var(--danger)" }}
              aria-hidden="true"
            >
              !
            </span>
          )}
          <div className="min-w-0">
            <div
              className="text-[12.5px] leading-[18px] font-medium"
              style={{ color: toast.kind === "ok" ? "var(--ink)" : "var(--danger)" }}
            >
              {toast.msg}
            </div>
            {toast.detail && (
              <div
                className="font-mono-code mt-[2px] truncate text-[10.5px] leading-[15px]"
                style={{ color: "var(--muted)" }}
                title={toast.detail}
              >
                {toast.detail}
              </div>
            )}
            {toast.path && (
              <button
                type="button"
                onClick={() => {
                  if (toast.path) void revealInFolder(toast.path);
                }}
                data-testid="sheets-toast-show-in-folder"
                className="kt-btn-secondary mt-[6px] flex h-[24px] items-center px-[8px] text-[11px] leading-[16px] font-medium"
                style={{ border: "1px solid var(--border-strong)", color: "var(--ink)" }}
              >
                Show in folder
              </button>
            )}
          </div>
        </div>
      )}
    </section>
  );
};

function countFilledCells(grid: CellView[][]): number {
  let count = 0;
  for (const row of grid) {
    for (const cell of row) {
      if (cell.computed !== "") count += 1;
    }
  }
  return count;
}
