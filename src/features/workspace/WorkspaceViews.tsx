import React, { useState, useRef, useEffect } from "react";
import {
  Plus,
  Trash2,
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
import { setSetting } from "../../lib/ipc";
import type { Project } from "../../lib/types";
import type { SidebarSection } from "../../app/Sidebar";
import { ArtifactPreviewCard } from "../home/ArtifactPreviewCard";

const PROJECT_ORBS = [
  { value: "#8FB3FF", label: "Cobalt" },
  { value: "#F2A37A", label: "Ember" },
  { value: "#7FD1B9", label: "Sea-glass" },
  { value: "#E58FD0", label: "Nebula" },
  { value: "#E8D48A", label: "Gold" },
];

const STARTER_PROJECTS = [
  { name: "Research brief", color: "#8FB3FF" },
  { name: "Launch deck", color: "#F2A37A" },
  { name: "Weekly planning", color: "#7FD1B9" },
];

interface WorkspaceViewsProps {
  section: Exclude<SidebarSection, "home">;
  onGoHome: () => void;
}

const KNOWLEDGE_ACCEPT = ".pdf,.docx,.xlsx,.pptx,.csv,.md,.txt";
const KNOWLEDGE_EXTENSIONS = new Set([".pdf", ".docx", ".xlsx", ".pptx", ".csv", ".md", ".txt"]);

interface KnowledgeFileEntry {
  id: string;
  name: string;
  chunks: number;
  size: number;
}

/** Dynamic Tauri invoke with graceful browser-mock fallback (returns ok:false outside Tauri). */
async function invokeProjectCommand(
  cmd: string,
  args: Record<string, unknown>,
): Promise<{ ok: boolean; result?: unknown }> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const result = await invoke(cmd, args);
    return { ok: true, result };
  } catch {
    return { ok: false };
  }
}

function estimateChunks(size: number): number {
  return Math.max(1, Math.ceil(size / 4096));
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

function chunkCountFromResult(result: unknown, fallback: number): number {
  if (result && typeof result === "object") {
    const r = result as Record<string, unknown>;
    const value = r.chunks ?? r.chunk_count ?? r.chunkCount ?? r.num_chunks ?? r.numChunks;
    if (typeof value === "number" && Number.isFinite(value) && value > 0) return Math.round(value);
  }
  return fallback;
}

const ProjectWorkspacePanel: React.FC<{ project: Project; onClose: () => void }> = ({ project, onClose }) => {
  const savedInstructions = useKotobaStore(
    (s) => s.bootstrap?.settings["project_instructions:" + project.id] ?? "",
  );
  const [folderPath, setFolderPath] = useState(project.path ?? "");
  const [mountedPath, setMountedPath] = useState(project.path ?? "");
  const [folderStatus, setFolderStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState<"connect" | "reindex" | null>(null);
  const [knowledgeFiles, setKnowledgeFiles] = useState<KnowledgeFileEntry[]>([]);
  const [knowledgeStatus, setKnowledgeStatus] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [instructions, setInstructions] = useState(() => savedInstructions || readLocalInstructions(project.id));
  const [instructionsStatus, setInstructionsStatus] = useState<string | null>(null);
  const instructionsDirtyRef = useRef(false);
  const prevSavedInstructionsRef = useRef(savedInstructions);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (savedInstructions !== prevSavedInstructionsRef.current) {
      prevSavedInstructionsRef.current = savedInstructions;
      if (!instructionsDirtyRef.current) setInstructions(savedInstructions);
    }
  }, [savedInstructions]);

  const handleConnectFolder = async () => {
    const path = folderPath.trim();
    if (!path || busy) return;
    setBusy("connect");
    setFolderStatus(null);
    try {
      const { ok } = await invokeProjectCommand('mount_project_folder', { projectId: project.id, path });
      setMountedPath(path);
      setFolderStatus(ok ? "Folder connected and indexed." : "Folder connected (browser mock \u2014 stored locally).");
    } finally {
      setBusy(null);
    }
  };

  const handleReindex = async () => {
    const path = folderPath.trim() || mountedPath;
    if (busy) return;
    if (!path) {
      setFolderStatus("Enter a local folder path to re-index.");
      return;
    }
    setBusy("reindex");
    setFolderStatus(null);
    try {
      const { ok } = await invokeProjectCommand('mount_project_folder', { projectId: project.id, path });
      setMountedPath(path);
      setFolderStatus(ok ? "Folder re-indexed." : "Folder re-indexed (browser mock \u2014 stored locally).");
    } finally {
      setBusy(null);
    }
  };

  const handleKnowledgeFiles = async (fileList: FileList | File[] | null) => {
    if (!fileList || fileList.length === 0) return;
    const files = Array.from(fileList).filter((file) => {
      const dot = file.name.lastIndexOf(".");
      if (dot === -1) return true;
      return KNOWLEDGE_EXTENSIONS.has(file.name.slice(dot).toLowerCase());
    });
    if (files.length === 0) {
      setKnowledgeStatus("Unsupported file type. Use .pdf, .docx, .xlsx, .pptx, .csv, .md, or .txt files.");
      return;
    }
    setKnowledgeStatus(null);
    for (const file of files) {
      const fallbackChunks = estimateChunks(file.size);
      const { ok, result } = await invokeProjectCommand('add_project_knowledge_file', {
        projectId: project.id,
        fileName: file.name,
        fileSize: file.size,
        path: file.name,
      });
      const entry: KnowledgeFileEntry = {
        id: `${file.name}-${file.size}-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
        name: file.name,
        chunks: ok ? chunkCountFromResult(result, fallbackChunks) : fallbackChunks,
        size: file.size,
      };
      setKnowledgeFiles((prev) => [...prev.filter((f) => f.name !== entry.name), entry]);
      setKnowledgeStatus(
        ok ? `${file.name} indexed.` : `${file.name} indexed (browser mock \u2014 stored locally).`,
      );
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

  const handleInstructionsChange = (value: string) => {
    instructionsDirtyRef.current = true;
    setInstructions(value);
    setInstructionsStatus("Saving\u2026");
    void saveInstructions(value);
  };

  return (
    <section
      data-testid="project-workspace-panel"
      data-project-id={project.id}
      aria-label={`Project workspace for ${project.name}`}
      className="ap-glass mt-[8px] rounded-[12px] p-[18px]"
      style={{ border: "1px solid var(--border)" }}
    >
      <div className="flex items-center justify-between gap-[12px]">
        <h2 className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>
          Project Workspace
        </h2>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close project workspace"
          className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
        >
          <X className="h-[14px] w-[14px]" strokeWidth={1.75} />
        </button>
      </div>

      <div className="mt-[16px]">
        <h3 className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
          Local Folder Mount
        </h3>
        <div className="mt-[8px] flex flex-wrap items-center gap-[8px]">
          <input
            type="text"
            data-testid="project-folder-input"
            value={folderPath}
            onChange={(e) => setFolderPath(e.target.value)}
            placeholder="Local folder path"
            aria-label="Local folder path"
            className="min-w-[220px] flex-1 rounded-[8px] px-[10px] py-[8px] text-[13px] leading-[18px] focus:outline-none"
            style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)", color: "var(--ink)" }}
          />
          <button
            type="button"
            data-testid="connect-folder-btn"
            onClick={() => void handleConnectFolder()}
            disabled={!folderPath.trim() || busy !== null}
            className="kt-btn-primary flex h-[34px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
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
        {folderStatus && (
          <p role="status" className="mt-[6px] text-[12px] leading-[16px]" style={{ color: "var(--ink-secondary)" }}>
            {folderStatus}
          </p>
        )}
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
          className="mt-[8px] rounded-[10px] p-[16px] text-center"
          style={{
            backgroundColor: isDragging ? "var(--surface-hover)" : "var(--surface-solid)",
            border: "1px dashed var(--border-strong)",
          }}
        >
          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
            Drag &amp; drop files here, or browse for files
          </p>
          <p className="mt-[4px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Supported: .pdf, .docx, .xlsx, .pptx, .csv, .md, .txt
          </p>
          <button
            type="button"
            data-testid="knowledge-upload-btn"
            onClick={() => fileInputRef.current?.click()}
            className="kt-btn-secondary mx-auto mt-[10px] flex h-[32px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
          >
            <Upload className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span>Upload files</span>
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
        {knowledgeStatus && (
          <p role="status" className="mt-[8px] text-[12px] leading-[16px]" style={{ color: "var(--ink-secondary)" }}>
            {knowledgeStatus}
          </p>
        )}
        {knowledgeFiles.length === 0 ? (
          <p className="mt-[10px] text-[12px] leading-[16px]" style={{ color: "var(--muted)" }}>
            No knowledge files indexed yet.
          </p>
        ) : (
          <ul className="mt-[10px] flex flex-col gap-[6px]">
            {knowledgeFiles.map((entry) => (
              <li
                key={entry.id}
                className="flex items-center justify-between gap-[12px] rounded-[8px] px-[10px] py-[8px]"
                style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)" }}
              >
                <div className="flex min-w-0 items-center gap-[8px]">
                  <FileText className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
                  <div className="min-w-0">
                    <div className="truncate text-[12.5px] leading-[16px] font-medium" style={{ color: "var(--ink)" }}>{entry.name}</div>
                    <div className="text-[11px] leading-[14px]" style={{ color: "var(--muted)" }}>{entry.chunks} chunks</div>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => setKnowledgeFiles((prev) => prev.filter((f) => f.id !== entry.id))}
                  aria-label={`Delete knowledge file ${entry.name}`}
                  className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
                >
                  <Trash2 className="h-[14px] w-[14px]" strokeWidth={1.6} />
                  <span className="sr-only">Delete</span>
                </button>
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
          onBlur={() => void saveInstructions(instructions)}
          placeholder="How should Apsis work on this project?"
          aria-label="Project custom instructions"
          rows={4}
          className="mt-[8px] w-full resize-y rounded-[8px] px-[10px] py-[8px] text-[13px] leading-[18px] focus:outline-none"
          style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border)", color: "var(--ink)" }}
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

  const inputRef = useRef<HTMLInputElement | null>(null);
  const colorMenuRef = useRef<HTMLDivElement | null>(null);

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
    try {
      await newProject({ name: trimmed, color: projColor });
      setProjName("");
    } finally {
      setSubmitting(false);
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
            {projects.length} {projects.length === 1 ? "orbit" : "orbits"}
          </span>
        </div>

        {/* Unified Project Docking Bar (sibling of the Home Composer) */}
        <form
          onSubmit={(e) => void handleCreateProject(e)}
          className="mt-[20px] max-w-[560px]"
        >
          <div className="ap-glass ap-composer-port flex h-[46px] items-center gap-[8px] rounded-[12px] pl-[10px] pr-[6px]">
            {/* Color Orb Trigger */}
            <div className="relative shrink-0" ref={colorMenuRef}>
              <button
                type="button"
                onClick={() => setColorMenuOpen((o) => !o)}
                aria-label={`Project color: ${activeOrb.label}`}
                aria-expanded={colorMenuOpen}
                title={`Orbit color: ${activeOrb.label}`}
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
                  className="absolute left-0 top-[40px] z-40 flex items-center gap-[6px] rounded-[10px] p-[8px]"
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
              className="kt-btn-primary flex h-[32px] shrink-0 items-center gap-[5px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
            >
              {hasName ? (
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
        </form>

        {projects.length === 0 ? (
          <div className="mt-[28px] max-w-[560px]">
            <div
              className="ap-glass rounded-[12px] p-[22px]"
              style={{ border: "1px solid var(--border)" }}
            >
              <h2
                className="text-[16px] leading-[22px] font-semibold tracking-[-0.015em]"
                style={{ color: "var(--ink)" }}
              >
                No orbits yet
              </h2>
              <p
                className="mt-[6px] max-w-[46ch] text-[13px] leading-[20px]"
                style={{ color: "var(--ink-secondary)" }}
              >
                Projects keep related sessions, files, and studio artifacts together in one dedicated orbit.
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
                    className="ap-glass kt-transition flex h-[52px] cursor-pointer items-center justify-between gap-[12px] rounded-[10px] px-[14px] hover:border-[var(--border-strong)]"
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
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          if (expanded) setExpandedProjectId(null);
                          void removeProject(p.id);
                        }}
                        aria-label={`Delete project ${p.name}`}
                        title="Delete project"
                        className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center"
                      >
                        <Trash2 className="h-[15px] w-[15px]" strokeWidth={1.6} />
                      </button>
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

        <div className="relative">
          <button
            type="button"
            onClick={() => setCreateMenuOpen((o) => !o)}
            aria-expanded={createMenuOpen}
            className="kt-btn-primary flex h-[34px] items-center gap-[6px] px-[12px] text-[13px] leading-[18px] font-semibold"
          >
            <Plus className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
            <span>New artifact</span>
          </button>

          {createMenuOpen && (
            <div
              role="menu"
              aria-label="Create new artifact"
              className="absolute right-0 top-[40px] z-40 w-[184px] rounded-[8px] p-[4px]"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                boxShadow: "var(--shadow-floating)",
              }}
            >
              {createButtons.map((btn) => (
                <button
                  key={btn.kind}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setCreateMenuOpen(false);
                    void createNewArtifact({
                      kind: btn.kind,
                      title: `Untitled ${btn.label}`,
                    });
                  }}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[6px] px-[8px] text-left text-[13px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span style={{ color: btn.color }} aria-hidden="true">
                    {btn.icon}
                  </span>
                  <span>{btn.label}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>

      {artifacts.length === 0 ? (
        <div
          className="ap-glass max-w-[540px] rounded-[12px] p-[22px]"
          style={{ border: "1px solid var(--border)" }}
        >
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
            Create a Doc, Slide deck, Sheet, Design, or Whiteboard above to start co-editing with Apsis.
          </p>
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
