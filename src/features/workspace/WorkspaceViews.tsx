import React, { useState, useRef, useEffect } from "react";
import {
  AlertTriangle,
  Plus,
  FileText,
  Presentation,
  Table2,
  Palette,
  PenTool,
  ChevronDown,
  CornerDownLeft,
  FolderOpen,
  RefreshCw,
  Upload,
  X,
} from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { setSetting, pickLocalFolder, setProjectMountMode } from "../../lib/ipc";
import type { Project, MountMode, Skill } from "../../lib/types";
import type { SidebarSection } from "../../app/Sidebar";
import { ArtifactPreviewCard } from "../home/ArtifactPreviewCard";
import { ConfirmDeleteButton } from "../../components/ConfirmDeleteButton";
import { useMenuKeyboard } from "../../app/useMenuKeyboard";

/**
 * Project accents pull straight from the 7-hue Studio Section Wheel, so a
 * project dot matches the binder edge in both Daylight Milk-Acetate and Night
 * Slate Binder instead of shipping stale warm-cream pastels.
 */
const PROJECT_ORBS = [
  { value: "var(--studio-chat)", label: "Ultramarine" },
  { value: "var(--studio-doc)", label: "Teal" },
  { value: "var(--studio-slides)", label: "Amber" },
  { value: "var(--studio-sheet)", label: "Grass" },
  { value: "var(--studio-design)", label: "Violet" },
  { value: "var(--studio-browser)", label: "Oxide" },
];

const STARTER_PROJECTS = [
  { name: "Research brief", color: "var(--studio-doc)" },
  { name: "Launch deck", color: "var(--studio-slides)" },
  { name: "Weekly planning", color: "var(--studio-sheet)" },
];

/** Crisp inline error chip shared by every panel on this page. */
const ErrorChip: React.FC<{ children: React.ReactNode; className?: string; testId?: string }> = ({
  children,
  className = "",
  testId,
}) => (
  <p
    role="alert"
    data-testid={testId}
    className={`flex items-start gap-[7px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[11.5px] leading-[16px] ${className}`}
    style={{
      backgroundColor: "var(--danger-bg)",
      border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
      color: "var(--danger)",
    }}
  >
    <AlertTriangle className="mt-[1px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
    <span className="min-w-0 flex-1">{children}</span>
  </p>
);

interface WorkspaceViewsProps {
  section: Exclude<SidebarSection, "home">;
  onGoHome: () => void;
}

const KNOWLEDGE_ACCEPT = ".pdf,.docx,.xlsx,.pptx,.csv,.md,.txt";
const KNOWLEDGE_EXTENSIONS = new Set([".pdf", ".docx", ".xlsx", ".pptx", ".csv", ".md", ".txt"]);

/** Plain-English labels for folder mount modes (values stay the same). */
const MOUNT_MODE_LABELS: Record<MountMode, string> = {
  read_only: "Read only",
  read_write_no_delete: "Edit files (no delete)",
  read_write: "Full access",
};

interface KnowledgeFileEntry {
  id: string;
  /** Real `knowledge_files.id` from the backend; null when the record had none. */
  backendId: string | null;
  name: string;
  chunks: number;
}

interface KnowledgeStatus {
  kind: "info" | "error";
  message: string;
}

/** Subset of the Rust `KnowledgeFileRecord` returned by the knowledge commands. */
interface KnowledgeFileRecord {
  id?: string;
  filename?: string;
  chunk_count?: number;
  file_path?: string | null;
}

/** Map a backend record to a list entry, keeping only what the panel shows. */
function knowledgeEntryFromRecord(record: KnowledgeFileRecord, fallbackName: string): KnowledgeFileEntry {
  const backendId = typeof record.id === "string" && record.id ? record.id : null;
  return {
    id: backendId ?? `${fallbackName}-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    backendId,
    name: typeof record.filename === "string" && record.filename ? record.filename : fallbackName,
    chunks:
      typeof record.chunk_count === "number" && Number.isFinite(record.chunk_count)
        ? Math.max(0, Math.round(record.chunk_count))
        : 0,
  };
}

function chunksLabel(chunks: number): string {
  if (chunks <= 0) return "No text extracted";
  return `${chunks} ${chunks === 1 ? "chunk" : "chunks"}`;
}

/** Dynamic Tauri invoke with graceful browser-mock fallback (returns ok:false outside Tauri). */
async function invokeProjectCommand(
  cmd: string,
  args: Record<string, unknown>,
): Promise<{ ok: boolean; result?: unknown; error?: string }> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const result = await invoke(cmd, args);
    return { ok: true, result };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : typeof err === "string" ? err : "Command failed.",
    };
  }
}

/** Read a File into a data URL (the backend strips the `data:…;base64,` prefix). */
function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === "string" && reader.result.length > 0) resolve(reader.result);
      else reject(new Error("file is empty"));
    };
    reader.onerror = () => reject(reader.error ?? new Error("file could not be read"));
    reader.readAsDataURL(file);
  });
}

function readLocalInstructions(projectId: string): string {
  try {
    return localStorage.getItem("project_instructions:" + projectId) ?? "";
  } catch {
    return "";
  }
}

function writeLocalInstructions(projectId: string, value: string): void {
  try {
    localStorage.setItem("project_instructions:" + projectId, value);
  } catch {
    /* localStorage unavailable (e.g. SSR) — setSetting is the source of truth */
  }
}

const ProjectWorkspacePanel: React.FC<{ project: Project; onClose: () => void }> = ({ project, onClose }) => {
  const savedInstructions = useKotobaStore(
    (s) => s.bootstrap?.settings["project_instructions:" + project.id] ?? "",
  );
  const [folderPath, setFolderPath] = useState(project.path ?? "");
  const [mountedPath, setMountedPath] = useState(project.path ?? "");
  const [folderStatus, setFolderStatus] = useState<KnowledgeStatus | null>(null);
  const [busy, setBusy] = useState<"connect" | "reindex" | null>(null);
  const [browseBusy, setBrowseBusy] = useState(false);
  const [mountMode, setMountMode] = useState<MountMode>(project.mount_mode ?? "read_only");
  const [mountBusy, setMountBusy] = useState(false);
  const [knowledgeFiles, setKnowledgeFiles] = useState<KnowledgeFileEntry[]>([]);
  const [knowledgeStatus, setKnowledgeStatus] = useState<KnowledgeStatus | null>(null);
  const [knowledgeLoading, setKnowledgeLoading] = useState(true);
  const [knowledgeLoadError, setKnowledgeLoadError] = useState<string | null>(null);
  const [knowledgeReloadKey, setKnowledgeReloadKey] = useState(0);
  const [knowledgeBusy, setKnowledgeBusy] = useState(false);
  const [deletingKnowledgeId, setDeletingKnowledgeId] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [instructions, setInstructions] = useState(() => savedInstructions || readLocalInstructions(project.id));
  const [instructionsStatus, setInstructionsStatus] = useState<string | null>(null);
  const instructionsDirtyRef = useRef(false);
  const instructionsSaveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingInstructionsRef = useRef<string | null>(null);
  const prevSavedInstructionsRef = useRef(savedInstructions);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (savedInstructions !== prevSavedInstructionsRef.current) {
      prevSavedInstructionsRef.current = savedInstructions;
      if (!instructionsDirtyRef.current) setInstructions(savedInstructions);
    }
  }, [savedInstructions]);

  const handleBrowseFolder = async () => {
    if (browseBusy || busy) return;
    setBrowseBusy(true);
    setFolderStatus(null);
    try {
      const picked = await pickLocalFolder();
      if (picked) {
        setFolderPath(picked);
        setFolderStatus({ kind: "info", message: `Picked: ${picked}` });
      } else {
        setFolderStatus({ kind: "info", message: "Folder pick cancelled." });
      }
    } catch (err) {
      setFolderStatus({
        kind: "error",
        message: err instanceof Error ? err.message : "Could not open folder picker.",
      });
    } finally {
      setBrowseBusy(false);
    }
  };

  const handleMountModeChange = async (value: string) => {
    const next = value as MountMode;
    setMountMode(next);
    setMountBusy(true);
    setFolderStatus(null);
    try {
      const updated = await setProjectMountMode(project.id, next);
      setMountMode(updated.mount_mode ?? next);
      useKotobaStore.setState((s) => ({
        projects: s.projects.map((p) => (p.id === updated.id ? updated : p)),
      }));
      setFolderStatus({ kind: "info", message: `Folder access: ${MOUNT_MODE_LABELS[next]}` });
    } catch (err) {
      setMountMode(mountMode);
      setFolderStatus({
        kind: "error",
        message: err instanceof Error ? err.message : "Could not update mount mode.",
      });
    } finally {
      setMountBusy(false);
    }
  };

  const handleConnectFolder = async () => {
    const path = folderPath.trim();
    if (!path || busy) return;
    setBusy("connect");
    setFolderStatus(null);
    try {
      const { ok, error } = await invokeProjectCommand('mount_project_folder', { projectId: project.id, path });
      if (!ok) {
        // Never report success — or mark the folder mounted — when the backend
        // refused (missing folder, permission error, or no desktop backend).
        setFolderStatus({
          kind: "error",
          message: `Could not connect folder: ${error ?? "unknown error"}`,
        });
        return;
      }
      setMountedPath(path);
      setFolderStatus({ kind: "info", message: "Folder connected and indexed." });
    } finally {
      setBusy(null);
    }
  };

  const handleReindex = async () => {
    const path = folderPath.trim() || mountedPath;
    if (busy) return;
    if (!path) {
      setFolderStatus({ kind: "error", message: "Enter a local folder path to re-index." });
      return;
    }
    setBusy("reindex");
    setFolderStatus(null);
    try {
      const { ok, error } = await invokeProjectCommand('mount_project_folder', { projectId: project.id, path });
      if (!ok) {
        setFolderStatus({
          kind: "error",
          message: `Could not re-index folder: ${error ?? "unknown error"}`,
        });
        return;
      }
      setMountedPath(path);
      setFolderStatus({ kind: "info", message: "Folder re-indexed." });
    } finally {
      setBusy(null);
    }
  };

  // Load the project's already-indexed knowledge files from the backend.
  // A failed load is an error with a retry, never a false “no files” empty
  // state that would hide a broken index behind a calm message.
  useEffect(() => {
    let cancelled = false;
    setKnowledgeFiles([]);
    setKnowledgeStatus(null);
    setKnowledgeLoadError(null);
    setKnowledgeLoading(true);
    const load = async () => {
      const { ok, result, error } = await invokeProjectCommand('list_project_knowledge_files', {
        projectId: project.id,
      });
      if (cancelled) return;
      setKnowledgeLoading(false);
      if (!ok || !Array.isArray(result)) {
        setKnowledgeLoadError(
          ok ? "The knowledge index returned an unexpected response." : error || "Could not load knowledge files.",
        );
        return;
      }
      setKnowledgeFiles(
        (result as KnowledgeFileRecord[]).map((record) => knowledgeEntryFromRecord(record, "knowledge file")),
      );
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [project.id, knowledgeReloadKey]);

  const handleKnowledgeFiles = async (fileList: FileList | File[] | null) => {
    if (!fileList || fileList.length === 0 || knowledgeBusy) return;
    const files = Array.from(fileList).filter((file) => {
      const dot = file.name.lastIndexOf(".");
      if (dot === -1) return true;
      return KNOWLEDGE_EXTENSIONS.has(file.name.slice(dot).toLowerCase());
    });
    if (files.length === 0) {
      setKnowledgeStatus({
        kind: "error",
        message: "Unsupported file type. Use .pdf, .docx, .xlsx, .pptx, .csv, .md, or .txt files.",
      });
      return;
    }
    setKnowledgeBusy(true);
    setKnowledgeStatus({
      kind: "info",
      message: files.length === 1 ? `Indexing ${files[0].name}\u2026` : `Indexing ${files.length} files\u2026`,
    });
    const failures: string[] = [];
    let added = 0;
    for (const file of files) {
      try {
        const dataUrl = await readFileAsDataUrl(file);
        const comma = dataUrl.indexOf(",");
        const base64Data = comma === -1 ? dataUrl : dataUrl.slice(comma + 1);
        const { ok, result, error } = await invokeProjectCommand('add_project_knowledge_file', {
          projectId: project.id,
          fileName: file.name,
          fileSize: file.size,
          base64Data,
          path: file.name,
        });
        if (!ok) {
          failures.push(`${file.name}: ${error || "could not be indexed"}`);
          continue;
        }
        const entry = knowledgeEntryFromRecord((result ?? {}) as KnowledgeFileRecord, file.name);
        setKnowledgeFiles((prev) => [...prev.filter((f) => f.name !== entry.name), entry]);
        added += 1;
      } catch (err) {
        failures.push(`${file.name}: ${err instanceof Error ? err.message : "could not be read"}`);
      }
    }
    setKnowledgeBusy(false);
    if (failures.length > 0) {
      setKnowledgeStatus({
        kind: "error",
        message: [added > 0 ? `${added} indexed.` : null, ...failures].filter(Boolean).join(" "),
      });
    } else {
      setKnowledgeStatus({
        kind: "info",
        message: added === 1 ? `${files[0].name} indexed.` : `${added} files indexed.`,
      });
    }
  };

  const handleDeleteKnowledgeFile = async (entry: KnowledgeFileEntry) => {
    if (deletingKnowledgeId !== null) return;
    setDeletingKnowledgeId(entry.id);
    setKnowledgeStatus(null);
    try {
      if (entry.backendId) {
        const { ok, error } = await invokeProjectCommand('delete_project_knowledge_file', {
          id: entry.backendId,
        });
        if (!ok) {
          setKnowledgeStatus({
            kind: "error",
            message: `Could not delete ${entry.name}: ${error || "backend error"}`,
          });
          return;
        }
      }
      setKnowledgeFiles((prev) => prev.filter((f) => f.id !== entry.id));
      setKnowledgeStatus({ kind: "info", message: `${entry.name} removed.` });
    } finally {
      setDeletingKnowledgeId(null);
    }
  };

  const saveInstructions = async (value: string) => {
    writeLocalInstructions(project.id, value);
    try {
      await setSetting('project_instructions:' + project.id, value);
      useKotobaStore.setState((s) => ({
        bootstrap: s.bootstrap
          ? { ...s.bootstrap, settings: { ...s.bootstrap.settings, ['project_instructions:' + project.id]: value } }
          : s.bootstrap,
      }));
      setInstructionsStatus("Saved");
    } catch {
      setInstructionsStatus("Saved locally");
    }
  };

  const flushPendingInstructions = () => {
    if (instructionsSaveTimerRef.current !== null) {
      clearTimeout(instructionsSaveTimerRef.current);
      instructionsSaveTimerRef.current = null;
    }
    const pending = pendingInstructionsRef.current;
    pendingInstructionsRef.current = null;
    if (pending !== null) {
      void saveInstructions(pending);
    }
  };

  const handleInstructionsBlur = () => {
    if (pendingInstructionsRef.current !== null) {
      flushPendingInstructions();
    } else {
      void saveInstructions(instructions);
    }
  };

  const handleInstructionsChange = (value: string) => {
    instructionsDirtyRef.current = true;
    setInstructions(value);
    setInstructionsStatus("Saving\u2026");
    // Debounced IPC: local input updates immediately, but setSetting /
    // bootstrap.settings are only written 400ms after the last keystroke.
    pendingInstructionsRef.current = value;
    if (instructionsSaveTimerRef.current !== null) {
      clearTimeout(instructionsSaveTimerRef.current);
    }
    instructionsSaveTimerRef.current = setTimeout(() => {
      instructionsSaveTimerRef.current = null;
      const pending = pendingInstructionsRef.current;
      pendingInstructionsRef.current = null;
      if (pending !== null) {
        void saveInstructions(pending);
      }
    }, 400);
  };

  useEffect(() => {
    return () => {
      if (instructionsSaveTimerRef.current !== null) {
        clearTimeout(instructionsSaveTimerRef.current);
        instructionsSaveTimerRef.current = null;
      }
      const pending = pendingInstructionsRef.current;
      pendingInstructionsRef.current = null;
      if (pending !== null) {
        void saveInstructions(pending);
      }
    };
    // saveInstructions captures project.id for this panel instance.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <section
      data-testid="project-workspace-panel"
      data-project-id={project.id}
      aria-label={`Project workspace for ${project.name}`}
      className="ap-glass mt-[8px] rounded-[var(--radius-card)] p-[18px]"
      style={{ border: "1px solid var(--border)" }}
    >
      <div className="flex items-start justify-between gap-[12px]">
        <div className="min-w-0">
          <h2 className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>
            Project Workspace
          </h2>
          <p className="mt-[1px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Local folder, knowledge files, and standing instructions.
          </p>
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close project workspace"
          title="Close"
          className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
        >
          <X className="h-[14px] w-[14px]" strokeWidth={1.75} />
        </button>
      </div>

      <div className="mt-[16px]">
        <h3 className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
          Project Folder
        </h3>
        <p className="mt-[2px] text-[12px] leading-[17px]" style={{ color: "var(--muted)" }}>
          Let Kotoba read files from a folder on this computer.
        </p>
        <div className="mt-[8px] flex flex-wrap items-center gap-[8px]">
          <button
            type="button"
            data-testid="browse-folder-btn"
            onClick={() => void handleBrowseFolder()}
            disabled={browseBusy || busy !== null}
            className="kt-btn-primary flex h-[34px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
          >
            <FolderOpen className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span>{browseBusy ? "Browsing…" : "Browse folder…"}</span>
          </button>
          <input
            type="text"
            data-testid="project-folder-input"
            value={folderPath}
            onChange={(e) => setFolderPath(e.target.value)}
            placeholder="Folder (optional)"
            aria-label="Folder path (optional)"
            className="min-w-[220px] flex-1 rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px] leading-[18px]"
            style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }}
          />
          <button
            type="button"
            data-testid="connect-folder-btn"
            onClick={() => void handleConnectFolder()}
            disabled={!folderPath.trim() || busy !== null}
            className="kt-btn-secondary flex h-[34px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
          >
            <FolderOpen className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Connect folder</span>
          </button>
          <button
            type="button"
            data-testid="re-index-btn"
            onClick={() => void handleReindex()}
            disabled={busy !== null}
            className="kt-btn-secondary flex h-[34px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
          >
            <RefreshCw className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Re-index</span>
          </button>
        </div>
        {mountedPath && (
          <p data-testid="mounted-folder-path" className="font-mono-code mt-[8px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Mounted: {mountedPath}
          </p>
        )}
        <div className="mt-[10px] flex flex-wrap items-center gap-[8px]">
          <label htmlFor={`mount-mode-${project.id}`} className="text-[12px] leading-[16px] font-medium" style={{ color: "var(--ink-secondary)" }}>
            Folder access
          </label>
          <select
            id={`mount-mode-${project.id}`}
            data-testid="mount-mode-select"
            value={mountMode}
            disabled={mountBusy}
            onChange={(e) => void handleMountModeChange(e.target.value)}
            aria-label="Mount mode"
            className="h-[34px] rounded-[var(--radius-control)] px-[10px] text-[12.5px] leading-[16px]"
            style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }}
          >
            <option value="read_only">Read only</option>
            <option value="read_write_no_delete">Edit files (no delete)</option>
            <option value="read_write">Full access</option>
          </select>
          {mountBusy && (
            <span className="text-[12px]" style={{ color: "var(--muted)" }}>Saving…</span>
          )}
        </div>
        {folderStatus &&
          (folderStatus.kind === "error" ? (
            <ErrorChip className="mt-[8px]" testId="folder-status">
              {folderStatus.message}
            </ErrorChip>
          ) : (
            <p
              role="status"
              data-testid="folder-status"
              className="mt-[8px] text-[12px] leading-[16px]"
              style={{ color: "var(--ink-secondary)" }}
            >
              {folderStatus.message}
            </p>
          ))}
      </div>

      <div className="mt-[20px]">
        <h3 className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
          Project Knowledge Files
        </h3>
        <div
          data-testid="knowledge-dropzone"
          onDragOver={(e) => { e.preventDefault(); setIsDragging(true); }}
          onDragLeave={() => setIsDragging(false)}
          onDrop={(e) => { e.preventDefault(); setIsDragging(false); void handleKnowledgeFiles(e.dataTransfer.files); }}
          className="mt-[8px] rounded-[var(--radius-card)] p-[16px] text-center"
          style={{
            backgroundColor: isDragging ? "var(--surface-hover)" : "var(--surface-solid)",
            border: isDragging ? "1px dashed var(--accent)" : "1px dashed var(--border-strong)",
            transition: "background-color 120ms ease-out, border-color 120ms ease-out",
          }}
        >
          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
            {isDragging ? "Drop to index these files" : "Drag & drop files here, or browse for files"}
          </p>
          <p className="mt-[4px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Supported: .pdf, .docx, .xlsx, .pptx, .csv, .md, .txt
          </p>
          <button
            type="button"
            data-testid="knowledge-upload-btn"
            onClick={() => fileInputRef.current?.click()}
            disabled={knowledgeBusy}
            aria-busy={knowledgeBusy}
            className="kt-btn-secondary mx-auto mt-[10px] flex h-[32px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
          >
            <Upload className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span>{knowledgeBusy ? "Uploading…" : "Upload files"}</span>
          </button>
          <input
            ref={fileInputRef}
            type="file"
            data-testid="knowledge-file-input"
            multiple
            accept={KNOWLEDGE_ACCEPT}
            aria-label="Upload project knowledge files"
            className="hidden"
            onChange={(e) => { void handleKnowledgeFiles(e.target.files); e.target.value = ""; }}
          />
        </div>
        {knowledgeStatus &&
          (knowledgeStatus.kind === "error" ? (
            <ErrorChip className="mt-[8px]" testId="knowledge-status">
              {knowledgeStatus.message}
            </ErrorChip>
          ) : (
            <p
              role="status"
              data-testid="knowledge-status"
              className="mt-[8px] text-[12px] leading-[16px]"
              style={{ color: "var(--ink-secondary)" }}
            >
              {knowledgeStatus.message}
            </p>
          ))}
        {knowledgeLoading ? (
          <div
            className="mt-[10px] flex flex-col gap-[6px]"
            aria-hidden="true"
            data-testid="knowledge-loading"
          >
            {[0, 1].map((row) => (
              <div
                key={row}
                className="flex items-center gap-[10px] rounded-[var(--radius-control)] px-[10px] py-[9px]"
                style={{ border: "1px solid var(--border)" }}
              >
                <span className="h-[12px] w-[12px] shrink-0 animate-pulse rounded-[3px]" style={{ backgroundColor: "var(--surface-2)" }} />
                <span className="h-[8px] flex-1 animate-pulse rounded-full" style={{ backgroundColor: "var(--surface-2)", maxWidth: row === 0 ? "46%" : "32%" }} />
              </div>
            ))}
            <span className="sr-only">Loading knowledge files…</span>
          </div>
        ) : knowledgeLoadError ? (
          <div className="mt-[10px] flex flex-wrap items-center gap-[8px]">
            <ErrorChip className="min-w-0 flex-1" testId="knowledge-load-error">
              {knowledgeLoadError}
            </ErrorChip>
            <button
              type="button"
              onClick={() => setKnowledgeReloadKey((k) => k + 1)}
              data-testid="knowledge-retry-btn"
              className="kt-btn-secondary flex h-[30px] shrink-0 items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <RefreshCw className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
              <span>Retry</span>
            </button>
          </div>
        ) : knowledgeFiles.length === 0 ? (
          <div
            data-testid="knowledge-empty"
            className="mt-[10px] flex items-center gap-[9px] rounded-[var(--radius-control)] px-[11px] py-[9px]"
            style={{ backgroundColor: "var(--surface-2)", border: "1px dashed var(--border)" }}
          >
            <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <div className="min-w-0">
              <div className="text-[12px] leading-[16px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                No knowledge files indexed yet
              </div>
              <div className="text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                Drop a PDF, doc, or sheet above and Kotoba can cite it in this project.
              </div>
            </div>
          </div>
        ) : (
          <ul className="mt-[10px] flex flex-col gap-[6px]">
            {knowledgeFiles.map((entry) => (
              <li
                key={entry.id}
                data-testid="knowledge-file-item"
                data-knowledge-id={entry.id}
                className="flex items-center justify-between gap-[12px] rounded-[var(--radius-control)] px-[10px] py-[8px]"
                style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)" }}
              >
                <div className="flex min-w-0 items-center gap-[8px]">
                  <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
                  <div className="min-w-0">
                    <div className="truncate text-[12.5px] leading-[16px] font-medium" style={{ color: "var(--ink)" }}>{entry.name}</div>
                    <div className="text-[11px] leading-[14px]" style={{ color: "var(--muted)" }}>{chunksLabel(entry.chunks)}</div>
                  </div>
                </div>
                <ConfirmDeleteButton
                  ariaLabel={`Delete knowledge file ${entry.name}`}
                  testId={`knowledge-delete-${entry.id}`}
                  onConfirm={() => void handleDeleteKnowledgeFile(entry)}
                  disabled={deletingKnowledgeId !== null}
                  iconClassName="h-[14px] w-[14px]"
                  className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
                >
                  <span className="sr-only">Delete</span>
                </ConfirmDeleteButton>
              </li>
            ))}
          </ul>
        )}
      </div>

      <div className="mt-[20px]">
        <label htmlFor={`project-instructions-${project.id}`} className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
          Project Custom Instructions
        </label>
        <textarea
          id={`project-instructions-${project.id}`}
          data-testid="project-instructions-input"
          value={instructions}
          onChange={(e) => handleInstructionsChange(e.target.value)}
          onBlur={handleInstructionsBlur}
          placeholder="How should Kotoba work on this project?"
          aria-label="Project custom instructions"
          rows={4}
          className="mt-[8px] w-full resize-y rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px] leading-[18px]"
          style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }}
        />
        {instructionsStatus && (
          <p role="status" className="mt-[6px] text-[12px] leading-[16px]" style={{ color: "var(--muted)" }}>
            {instructionsStatus}
          </p>
        )}
      </div>
    </section>
  );
};

const SkillsPanel: React.FC = () => {
  const skills = useKotobaStore((s) => s.skills);
  const refreshSkills = useKotobaStore((s) => s.refreshSkills);
  const createSkill = useKotobaStore((s) => s.createSkill);
  const updateSkill = useKotobaStore((s) => s.updateSkill);
  const deleteSkill = useKotobaStore((s) => s.deleteSkill);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [instructions, setInstructions] = useState("");
  const [slug, setSlug] = useState("");
  const [showSlugAdvanced, setShowSlugAdvanced] = useState(false);
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void refreshSkills().catch(() => {});
  }, [refreshSkills]);

  const effectiveSlug = slug.trim() || name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !instructions.trim() || !effectiveSlug || busy) return;
    setBusy(true);
    setError(null);
    try {
      await createSkill({ name: name.trim(), slug: effectiveSlug, description: description.trim() || null, instructions: instructions.trim() });
      setName("");
      setSlug("");
      setDescription("");
      setInstructions("");
      setShowCreateForm(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not add instruction.");
    } finally {
      setBusy(false);
    }
  };

  const handleToggle = async (skill: Skill) => {
    setError(null);
    try {
      await updateSkill({ id: skill.id, enabled: !skill.enabled });
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not update skill.");
    }
  };

  const handleDelete = async (id: string) => {
    setError(null);
    try {
      await deleteSkill(id);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not delete skill.");
    }
  };

  return (
    <section data-testid="skills-panel" aria-label="Reusable Instructions" className="ap-glass mt-[28px] max-w-[740px] rounded-[var(--radius-card)] p-[18px]" style={{ border: "1px solid var(--border)" }}>
      <div className="flex items-baseline justify-between gap-[12px]">
        <h2 className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Reusable Instructions</h2>
        <span className="font-mono-code text-[11.5px]" style={{ color: "var(--muted)" }}>{skills.length} {skills.length === 1 ? "instruction" : "instructions"}</span>
      </div>
      <p className="mt-[4px] text-[12px] leading-[17px]" style={{ color: "var(--muted)" }}>Save a writing style or checklist Kotoba follows automatically.</p>
      <div className="mt-[12px]">
        <button
          type="button"
          data-testid="toggle-skill-form"
          onClick={() => {
            setShowCreateForm((open) => !open);
            setError(null);
          }}
          aria-expanded={showCreateForm}
          className="kt-btn-secondary flex h-[34px] items-center gap-[6px] px-[12px] text-[12.5px] font-medium"
        >
          {showCreateForm ? (
            <X className="h-[14px] w-[14px]" strokeWidth={1.9} aria-hidden="true" />
          ) : (
            <Plus className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
          )}
          <span>{showCreateForm ? "Cancel" : "Add instruction"}</span>
        </button>
      </div>
      {showCreateForm && (
        <form onSubmit={(e) => void handleCreate(e)} className="mt-[10px] flex flex-col gap-[8px]">
          <div className="flex flex-wrap gap-[8px]">
            <input type="text" data-testid="skill-name-input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Instruction name" aria-label="Instruction name" className="min-w-[160px] flex-1 rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px]" style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }} />
          </div>
          {showSlugAdvanced && (
            <input type="text" data-testid="skill-slug-input" value={slug} onChange={(e) => setSlug(e.target.value)} placeholder="Short id (optional)" aria-label="Instruction short id" className="min-w-[140px] w-full rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px]" style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }} />
          )}
          <button type="button" onClick={() => setShowSlugAdvanced((v) => !v)} aria-expanded={showSlugAdvanced} className="w-fit text-[12px] leading-[16px] font-medium underline decoration-[1px] underline-offset-[3px]" style={{ color: "var(--muted)" }}>
            {showSlugAdvanced ? "Hide advanced options" : "Show advanced options"}
          </button>
          <input type="text" data-testid="skill-description-input" value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Description (optional)" aria-label="Instruction description" className="w-full rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px]" style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }} />
          <textarea data-testid="skill-instructions-input" value={instructions} onChange={(e) => setInstructions(e.target.value)} placeholder="What should Kotoba do?" aria-label="Instruction details" rows={3} className="w-full resize-y rounded-[var(--radius-control)] px-[10px] py-[8px] text-[13px]" style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }} />
          {error && <ErrorChip>{error}</ErrorChip>}
          <button type="submit" data-testid="create-skill-btn" disabled={!name.trim() || !instructions.trim() || !effectiveSlug || busy} className="kt-btn-secondary flex h-[34px] w-fit items-center gap-[6px] px-[12px] text-[12.5px] font-medium" style={{ border: "1px solid var(--border-strong)" }}>
            <Plus className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
            <span>{busy ? "Adding…" : "Add instruction"}</span>
          </button>
        </form>
      )}
      {!showCreateForm && error && <ErrorChip className="mt-[8px]">{error}</ErrorChip>}
      {skills.length === 0 ? (
        <div
          className="mt-[12px] flex items-center gap-[9px] rounded-[var(--radius-control)] px-[11px] py-[9px]"
          style={{ backgroundColor: "var(--surface-2)", border: "1px dashed var(--border)" }}
        >
          <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
          <div className="min-w-0">
            <div className="text-[12px] leading-[16px] font-medium" style={{ color: "var(--ink-secondary)" }}>
              No reusable instructions yet
            </div>
            <div className="text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
              Add one voice, checklist, or format and Kotoba will follow it automatically.
            </div>
          </div>
        </div>
      ) : (
        <ul className="mt-[12px] flex flex-col gap-[8px]">
          {skills.map((skill) => (
            <li key={skill.id} data-testid="skill-item" data-skill-id={skill.id} className="flex items-start justify-between gap-[12px] rounded-[var(--radius-control)] px-[10px] py-[8px]" style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)" }}>
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-[6px]">
                  <span className="truncate text-[13px] font-medium" style={{ color: "var(--ink)" }}>{skill.name}</span>
                  <span
                    className="font-mono-code shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px] tracking-[0.08em] uppercase"
                    style={{
                      backgroundColor: skill.enabled ? "var(--accent-soft)" : "var(--surface-2)",
                      color: skill.enabled ? "var(--accent)" : "var(--muted)",
                    }}
                  >
                    {skill.enabled ? "enabled" : "disabled"}
                  </span>
                </div>
                {skill.description && <p className="mt-[2px] truncate text-[12px]" style={{ color: "var(--ink-secondary)" }}>{skill.description}</p>}
                {skill.instructions && <p className="mt-[2px] line-clamp-2 font-mono-code text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>{skill.instructions}</p>}
              </div>
              <div className="flex shrink-0 items-center gap-[6px]">
                <button type="button" data-testid={`skill-toggle-${skill.id}`} onClick={() => void handleToggle(skill)} aria-pressed={skill.enabled} aria-label={`${skill.enabled ? "Disable" : "Enable"} skill ${skill.name}`} className="kt-btn-secondary flex h-[30px] items-center px-[10px] text-[12px] font-medium">
                  {skill.enabled ? "Disable" : "Enable"}
                </button>
                <ConfirmDeleteButton ariaLabel={`Delete skill ${skill.name}`} testId={`skill-delete-${skill.id}`} onConfirm={() => void handleDelete(skill.id)} iconClassName="h-[14px] w-[14px]" className="kt-btn-icon flex h-[30px] w-[30px] items-center justify-center" />
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
};

export const WorkspaceViews: React.FC<WorkspaceViewsProps> = ({ section }) => {
  const projects = useKotobaStore((s) => s.projects);
  const artifacts = useKotobaStore((s) => s.artifacts);
  const newProject = useKotobaStore((s) => s.newProject);
  const removeProject = useKotobaStore((s) => s.removeProject);
  const createNewArtifact = useKotobaStore((s) => s.createNewArtifact);
  const openArtifact = useKotobaStore((s) => s.openArtifact);
  const [expandedProjectId, setExpandedProjectId] = useState<string | null>(null);

  const [projName, setProjName] = useState("");
  const [projColor, setProjColor] = useState(PROJECT_ORBS[0].value);
  const [colorMenuOpen, setColorMenuOpen] = useState(false);
  const [createMenuOpen, setCreateMenuOpen] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [projectError, setProjectError] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [artifactError, setArtifactError] = useState<string | null>(null);
  const [creatingKind, setCreatingKind] = useState<string | null>(null);

  const inputRef = useRef<HTMLInputElement | null>(null);
  const colorMenuRef = useRef<HTMLDivElement | null>(null);
  const createMenuRef = useRef<HTMLDivElement | null>(null);
  const createTriggerRef = useRef<HTMLButtonElement | null>(null);
  // APG menu-button behaviour for the New-artifact menu (roving tabindex,
  // arrows/Home/End, typeahead, Escape + focus return). The menu unmounts on
  // selection, so `onRequestClose` is also what item clicks call.
  const createMenu = useMenuKeyboard({
    open: createMenuOpen,
    containerRef: createMenuRef,
    triggerRef: createTriggerRef,
    onRequestOpen: () => setCreateMenuOpen(true),
    onRequestClose: () => setCreateMenuOpen(false),
  });

  useEffect(() => {
    if (!colorMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (colorMenuRef.current && !colorMenuRef.current.contains(e.target as Node)) {
        setColorMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setColorMenuOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [colorMenuOpen]);

  const handleCreateProject = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = projName.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    setProjectError(null);
    try {
      await newProject({ name: trimmed, color: projColor });
      setProjName("");
    } catch (err) {
      setProjectError(err instanceof Error ? err.message : "Could not create project.");
    } finally {
      setSubmitting(false);
    }
  };

  const handleCreateArtifact = async (kind: string, label: string) => {
    if (creatingKind) return;
    setCreatingKind(kind);
    setArtifactError(null);
    try {
      await createNewArtifact({ kind, title: `Untitled ${label}` });
      setCreateMenuOpen(false);
    } catch (err) {
      setArtifactError(err instanceof Error ? err.message : `Could not create ${label}.`);
    } finally {
      setCreatingKind(null);
    }
  };

  const handleDeleteProject = async (p: { id: string; name: string }) => {
    setDeleteError(null);
    try {
      await removeProject(p.id);
    } catch (err) {
      setDeleteError(
        err instanceof Error
          ? `Could not delete ${p.name}: ${err.message}`
          : `Could not delete ${p.name}.`,
      );
    }
  };

  if (section === "projects") {
    const activeOrb = PROJECT_ORBS.find((o) => o.value === projColor) ?? PROJECT_ORBS[0];
    const hasName = projName.trim().length > 0;

    return (
      <div className="mx-auto w-full max-w-[740px] px-[28px] pb-[48px] pt-[48px]">
        <div className="flex items-baseline justify-between gap-[12px]">
          <h1
            className="inline-flex items-baseline gap-[5px] text-[28px] leading-[34px] font-semibold tracking-[-0.025em]"
            style={{ color: "var(--ink)" }}
          >
            <span>Projects</span>
            <span
              className="inline-block h-[6px] w-[6px] rounded-full"
              style={{ backgroundColor: "var(--presence-cyan)" }}
              aria-hidden="true"
            />
          </h1>
          <span
            className="font-mono-code tabular-nums text-[11.5px] leading-[16px]"
            style={{ color: "var(--muted)" }}
          >
            {projects.length} {projects.length === 1 ? "project" : "projects"}
          </span>
        </div>

        {/* Unified Project Docking Bar (sibling of the Home Composer) */}
        <form
          onSubmit={(e) => void handleCreateProject(e)}
          className="mt-[20px] max-w-[560px]"
        >
          <div className="ap-glass ap-composer-port flex h-[46px] items-center gap-[8px] rounded-[var(--radius-card)] pr-[6px] pl-[10px]">
            {/* Color Orb Trigger */}
            <div className="relative shrink-0" ref={colorMenuRef}>
              <button
                type="button"
                onClick={() => setColorMenuOpen((o) => !o)}
                aria-label={`Project color: ${activeOrb.label}`}
                aria-expanded={colorMenuOpen}
                title={`Project color: ${activeOrb.label}`}
                className="kt-btn-secondary flex h-[32px] items-center gap-[5px] px-[7px]"
              >
                <span
                  className="h-[12px] w-[12px] rounded-full"
                  style={{ backgroundColor: projColor }}
                  aria-hidden="true"
                />
                <ChevronDown
                  className="h-[12px] w-[12px]"
                  strokeWidth={1.75}
                  style={{ color: "var(--muted)" }}
                  aria-hidden="true"
                />
              </button>

              {colorMenuOpen && (
                <div
                  role="radiogroup"
                  aria-label="Choose project color"
                  className="absolute top-[40px] left-0 z-40 flex items-center gap-[6px] rounded-[var(--radius-control)] p-[8px]"
                  style={{
                    backgroundColor: "var(--surface-solid)",
                    border: "1px solid var(--border-strong)",
                    boxShadow: "var(--shadow-floating)",
                  }}
                >
                  {PROJECT_ORBS.map((orb) => {
                    const selected = projColor === orb.value;
                    return (
                      <button
                        key={orb.value}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        aria-label={orb.label}
                        title={orb.label}
                        onClick={() => {
                          setProjColor(orb.value);
                          setColorMenuOpen(false);
                          inputRef.current?.focus();
                        }}
                        className="kt-transition flex h-[28px] w-[28px] items-center justify-center rounded-full hover:bg-[var(--surface-hover)]"
                      >
                        <span
                          className="h-[14px] w-[14px] rounded-full transition-transform"
                          style={{
                            backgroundColor: orb.value,
                            boxShadow: selected
                              ? `0 0 0 2px var(--surface-solid), 0 0 0 4px ${orb.value}`
                              : undefined,
                            transform: selected ? "scale(1.1)" : undefined,
                          }}
                        />
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            <span
              className="h-[18px] w-px shrink-0"
              style={{ backgroundColor: "var(--border)" }}
              aria-hidden="true"
            />

            <input
              ref={inputRef}
              type="text"
              value={projName}
              onChange={(e) => setProjName(e.target.value)}
              placeholder="Name a new project…"
              aria-label="New project name"
              className="min-w-0 flex-1 bg-transparent text-[14px] leading-[20px] focus:outline-none"
              style={{ color: "var(--ink)" }}
            />

            <button
              type="submit"
              disabled={!hasName || submitting}
              aria-busy={submitting}
              className="kt-btn-primary flex h-[32px] shrink-0 items-center gap-[5px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
            >
              {submitting ? (
                <>
                  <span
                    aria-hidden="true"
                    className="h-[10px] w-[10px] animate-spin rounded-full"
                    style={{ border: "1.5px solid var(--accent-btn-ink)", borderTopColor: "transparent" }}
                  />
                  <span>Creating…</span>
                </>
              ) : hasName ? (
                <>
                  <Plus className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
                  <span>Create</span>
                </>
              ) : (
                <>
                  <CornerDownLeft className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
                  <span>Create</span>
                </>
              )}
            </button>
          </div>
          {projectError && (
            <ErrorChip className="mt-[8px]" testId="project-create-error">
              {projectError}
            </ErrorChip>
          )}
        </form>

        {deleteError && (
          <ErrorChip className="mt-[12px] max-w-[560px]" testId="project-delete-error">
            {deleteError}
          </ErrorChip>
        )}

        {projects.length === 0 ? (
          <div className="mt-[28px] max-w-[560px]">
            <div
              className="ap-glass rounded-[var(--radius-card)] p-[22px]"
              style={{ border: "1px solid var(--border)" }}
            >
              <span
                aria-hidden="true"
                className="mb-[10px] flex h-[30px] w-[30px] items-center justify-center rounded-[var(--radius-control)]"
                style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
              >
                <FolderOpen className="h-[15px] w-[15px]" strokeWidth={1.75} />
              </span>
              <h2
                className="text-[16px] leading-[22px] font-semibold tracking-[-0.015em]"
                style={{ color: "var(--ink)" }}
              >
                No projects yet
              </h2>
              <p
                className="mt-[6px] max-w-[46ch] text-[13px] leading-[20px]"
                style={{ color: "var(--ink-secondary)" }}
              >
                Projects keep related sessions, files, and studio artifacts together in one place.
              </p>

              <div className="mt-[16px] flex flex-wrap items-center gap-[8px]">
                {STARTER_PROJECTS.map((starter) => (
                  <button
                    key={starter.name}
                    type="button"
                    onClick={() => {
                      setProjName(starter.name);
                      setProjColor(starter.color);
                      inputRef.current?.focus();
                    }}
                    className="kt-transition inline-flex h-[30px] items-center gap-[7px] rounded-full px-[12px] text-[12px] leading-[16px] font-medium hover:border-[var(--border-strong)] hover:bg-[var(--surface-hover)]"
                    style={{
                      backgroundColor: "var(--surface-solid)",
                      border: "1px solid var(--border)",
                      color: "var(--ink-secondary)",
                    }}
                  >
                    <span
                      className="h-[7px] w-[7px] rounded-full"
                      style={{ backgroundColor: starter.color }}
                      aria-hidden="true"
                    />
                    <span>{starter.name}</span>
                  </button>
                ))}
              </div>
            </div>
          </div>
        ) : (
          <div className="mt-[28px] flex flex-col gap-[8px]">
            {projects.map((p) => {
              const expanded = expandedProjectId === p.id;
              return (
                <div key={p.id}>
                  <div
                    role="button"
                    tabIndex={0}
                    aria-expanded={expanded}
                    aria-controls={`project-workspace-${p.id}`}
                    aria-label={`${expanded ? "Collapse" : "Expand"} project ${p.name}`}
                    data-testid="project-card"
                    data-project-id={p.id}
                    onClick={() => setExpandedProjectId(expanded ? null : p.id)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setExpandedProjectId(expanded ? null : p.id);
                      }
                    }}
                    className="ap-glass kt-transition flex h-[52px] cursor-pointer items-center justify-between gap-[12px] rounded-[var(--radius-card)] px-[14px] hover:border-[var(--border-strong)]"
                    style={{ border: "1px solid var(--border)" }}
                  >
                    <div className="flex min-w-0 items-center gap-[12px]">
                      <span
                        className="h-[10px] w-[10px] shrink-0 rounded-full"
                        style={{ backgroundColor: p.color || "var(--accent)" }}
                        aria-hidden="true"
                      />
                      <div className="min-w-0">
                        <div
                          className="truncate text-[13.5px] leading-[18px] font-medium"
                          style={{ color: "var(--ink)" }}
                        >
                          {p.name}
                        </div>
                        {p.path && (
                          <div
                            className="font-mono-code truncate text-[11px] leading-[16px]"
                            style={{ color: "var(--muted)" }}
                          >
                            {p.path}
                          </div>
                        )}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-[4px]">
                      <ChevronDown
                        className="h-[14px] w-[14px] transition-transform"
                        strokeWidth={1.75}
                        style={{ color: "var(--muted)", transform: expanded ? "rotate(180deg)" : undefined }}
                        aria-hidden="true"
                      />
                      <ConfirmDeleteButton
                        ariaLabel={`Delete project ${p.name}`}
                        title="Delete project"
                        stopPropagation
                        onConfirm={() => {
                          if (expanded) setExpandedProjectId(null);
                          void handleDeleteProject(p);
                        }}
                        iconClassName="h-[15px] w-[15px]"
                        className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center hover:text-[var(--danger)]"
                      />
                    </div>
                  </div>
                  {expanded && (
                    <div id={`project-workspace-${p.id}`}>
                      <ProjectWorkspacePanel project={p} onClose={() => setExpandedProjectId(null)} />
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
        <SkillsPanel />
      </div>
    );
  }

  const createButtons: { kind: string; label: string; icon: React.ReactNode; color: string }[] = [
    { kind: "doc", label: "Doc", icon: <FileText className="h-4 w-4" strokeWidth={1.75} />, color: "var(--studio-doc)" },
    { kind: "slides", label: "Slides", icon: <Presentation className="h-4 w-4" strokeWidth={1.75} />, color: "var(--studio-slides)" },
    { kind: "sheet", label: "Sheet", icon: <Table2 className="h-4 w-4" strokeWidth={1.75} />, color: "var(--studio-sheet)" },
    { kind: "design", label: "Design", icon: <Palette className="h-4 w-4" strokeWidth={1.75} />, color: "var(--studio-design)" },
    { kind: "whiteboard", label: "Whiteboard", icon: <PenTool className="h-4 w-4" strokeWidth={1.75} />, color: "var(--studio-whiteboard)" },
  ];

  return (
    <div className="mx-auto w-full max-w-[920px] px-[28px] pb-[48px] pt-[48px]">
      <div className="mb-[24px] flex flex-wrap items-center justify-between gap-[12px]">
        <div className="flex items-baseline gap-[10px]">
          <h1
            className="inline-flex items-baseline gap-[5px] text-[28px] leading-[34px] font-semibold tracking-[-0.025em]"
            style={{ color: "var(--ink)" }}
          >
            <span>Artifacts</span>
            <span
              className="inline-block h-[6px] w-[6px] rounded-full"
              style={{ backgroundColor: "var(--presence-cyan)" }}
              aria-hidden="true"
            />
          </h1>
          <span
            className="font-mono-code tabular-nums text-[11.5px] leading-[16px]"
            style={{ color: "var(--muted)" }}
          >
            {artifacts.length} {artifacts.length === 1 ? "artifact" : "artifacts"}
          </span>
        </div>

        <div className="relative" ref={createMenuRef} onBlur={createMenu.onWrapperBlur}>
          <button
            type="button"
            ref={createTriggerRef}
            onClick={createMenu.onTriggerClick}
            onKeyDown={createMenu.onTriggerKeyDown}
            aria-expanded={createMenuOpen}
            aria-haspopup="menu"
            aria-controls="workspace-create-menu"
            data-testid="workspace-create-menu-btn"
            className="kt-btn-primary flex h-[34px] items-center gap-[6px] px-[12px] text-[13px] leading-[18px] font-semibold"
          >
            <Plus className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
            <span>New artifact</span>
          </button>

          {createMenuOpen && (
            <div
              id="workspace-create-menu"
              role="menu"
              aria-label="Create new artifact"
              onKeyDown={createMenu.onMenuKeyDown}
              className="absolute top-[40px] right-0 z-40 w-[184px] rounded-[var(--radius-control)] p-[4px]"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                boxShadow: "var(--shadow-floating)",
              }}
            >
              {createButtons.map((btn, index) => (
                <button
                  key={btn.kind}
                  {...createMenu.getItemProps(index)}
                  type="button"
                  role="menuitem"
                  disabled={creatingKind !== null}
                  onClick={() => void handleCreateArtifact(btn.kind, btn.label)}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[var(--radius-control)] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)] disabled:opacity-60"
                  style={{ color: "var(--ink)" }}
                >
                  <span style={{ color: btn.color }} aria-hidden="true">
                    {btn.icon}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{btn.label}</span>
                  {creatingKind === btn.kind && (
                    <span
                      aria-hidden="true"
                      className="h-[10px] w-[10px] shrink-0 animate-spin rounded-full"
                      style={{ border: "1.5px solid var(--border-strong)", borderTopColor: "var(--accent)" }}
                    />
                  )}
                </button>
              ))}
            </div>
          )}
        </div>
      </div>

      {artifactError && (
        <ErrorChip className="mb-[14px] max-w-[540px]" testId="artifact-create-error">
          {artifactError}
        </ErrorChip>
      )}

      {artifacts.length === 0 ? (
        <div
          className="ap-glass max-w-[540px] rounded-[var(--radius-card)] p-[22px]"
          style={{ border: "1px solid var(--border)" }}
        >
          <span
            aria-hidden="true"
            className="mb-[10px] flex h-[30px] w-[30px] items-center justify-center rounded-[var(--radius-control)]"
            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          >
            <FileText className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </span>
          <h2
            className="text-[16px] leading-[22px] font-semibold tracking-[-0.015em]"
            style={{ color: "var(--ink)" }}
          >
            No artifacts yet
          </h2>
          <p
            className="mt-[6px] text-[13px] leading-[20px]"
            style={{ color: "var(--ink-secondary)" }}
          >
            Create a Doc, Slide deck, Sheet, Design, or Whiteboard to start co-editing with Kotoba.
          </p>
          <div className="mt-[14px] flex flex-wrap items-center gap-[8px]">
            {createButtons.map((btn) => (
              <button
                key={btn.kind}
                type="button"
                onClick={() => void handleCreateArtifact(btn.kind, btn.label)}
                disabled={creatingKind !== null}
                className="kt-transition inline-flex h-[30px] items-center gap-[7px] rounded-full px-[12px] text-[12px] leading-[16px] font-medium hover:border-[var(--border-strong)] hover:bg-[var(--surface-hover)] disabled:opacity-60"
                style={{
                  backgroundColor: "var(--surface-solid)",
                  border: "1px solid var(--border)",
                  color: "var(--ink-secondary)",
                }}
              >
                <span style={{ color: btn.color }} aria-hidden="true">
                  {btn.icon}
                </span>
                <span>{btn.label}</span>
              </button>
            ))}
          </div>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-[12px] sm:grid-cols-2 lg:grid-cols-3">
          {artifacts.map((artifact) => (
            <ArtifactPreviewCard
              key={artifact.id}
              artifact={artifact}
              onOpen={openArtifact}
            />
          ))}
        </div>
      )}
    </div>
  );
};
