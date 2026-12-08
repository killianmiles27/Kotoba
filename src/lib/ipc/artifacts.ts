/**
 * Artifact domain: CRUD, versions, comments, export and document streaming.
 * Browser-fallback state lives here so the studios can be developed without
 * the Rust backend.
 */
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  Artifact,
  ArtifactComment,
  ArtifactVersion,
  CreateArtifactInput,
  DocStreamEvent,
  ExportResult,
  UpdateArtifactInput,
} from "../types";
import { invoke, isTauri, uid } from "./core";

export type { DocOutlineSection } from "../types";

const MOCK_NOW = new Date().toISOString();
const mockArtifacts: Artifact[] = [
  {
    id: "mock-art-1",
    conversation_id: "mock-conv-1",
    project_id: null,
    kind: "doc",
    title: "Welcome document",
    content_json: "{}",
    created_at: MOCK_NOW,
    updated_at: MOCK_NOW,
  },
];
const mockVersions = new Map<string, ArtifactVersion[]>();
const mockComments = new Map<string, ArtifactComment[]>();

/** Snapshot of browser-fallback artifacts for the app bootstrap. */
export function getMockArtifactsSnapshot(): Artifact[] {
  return [...mockArtifacts];
}

export async function listArtifacts(): Promise<Artifact[]> {
  if (!isTauri()) return [...mockArtifacts];
  return invoke<Artifact[]>("list_artifacts");
}

export async function createArtifact(input: CreateArtifactInput): Promise<Artifact> {
  if (!isTauri()) {
    const artifact: Artifact = {
      id: uid(),
      conversation_id: input.conversation_id ?? null,
      project_id: input.project_id ?? null,
      kind: input.kind,
      title: input.title.trim() || "Untitled document",
      content_json: input.content_json ?? "{}",
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    mockArtifacts.unshift(artifact);
    mockVersions.set(artifact.id, [{ id: uid(), artifact_id: artifact.id, version: 1, content_json: artifact.content_json, created_at: artifact.created_at }]);
    mockComments.set(artifact.id, []);
    return artifact;
  }
  return invoke<Artifact>("create_artifact", { input });
}

export async function getArtifact(id: string): Promise<Artifact> {
  if (!isTauri()) {
    const found = mockArtifacts.find((a) => a.id === id);
    if (!found) throw new Error(`artifact not found: ${id}`);
    return { ...found };
  }
  return invoke<Artifact>("get_artifact", { id });
}

export async function updateArtifact(id: string, patch: UpdateArtifactInput): Promise<Artifact> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === id);
    if (idx === -1) throw new Error(`artifact not found: ${id}`);
    const current = mockArtifacts[idx];
    const updated: Artifact = {
      ...current,
      ...(patch.title != null && patch.title.trim() ? { title: patch.title } : {}),
      ...(patch.content_json != null && patch.content_json.trim() ? { content_json: patch.content_json } : {}),
      updated_at: new Date().toISOString(),
    };
    mockArtifacts[idx] = updated;
    if (patch.save_version) {
      const list = mockVersions.get(id) ?? [];
      list.unshift({ id: uid(), artifact_id: id, version: list.length + 1, content_json: updated.content_json, created_at: updated.updated_at });
      mockVersions.set(id, list);
    }
    return updated;
  }
  return invoke<Artifact>("update_artifact", {
    id,
    title: patch.title ?? null,
    contentJson: patch.content_json ?? null,
    saveVersion: patch.save_version ?? false,
  });
}

// Alias matching the Rust `update_artifact` command name.
export async function updateArtifactCmd(id: string, patch: UpdateArtifactInput): Promise<Artifact> {
  return updateArtifact(id, patch);
}

export async function duplicateArtifact(id: string): Promise<Artifact> {
  if (!isTauri()) {
    const found = mockArtifacts.find((a) => a.id === id);
    if (!found) throw new Error(`artifact not found: ${id}`);
    const copy: Artifact = { ...found, id: uid(), title: `${found.title} (Copy)`, created_at: new Date().toISOString(), updated_at: new Date().toISOString() };
    mockArtifacts.unshift(copy);
    mockVersions.set(copy.id, [{ id: uid(), artifact_id: copy.id, version: 1, content_json: copy.content_json, created_at: copy.created_at }]);
    mockComments.set(copy.id, []);
    return copy;
  }
  return invoke<Artifact>("duplicate_artifact", { id });
}

export async function deleteArtifact(id: string): Promise<void> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === id);
    if (idx !== -1) mockArtifacts.splice(idx, 1);
    mockVersions.delete(id);
    mockComments.delete(id);
    return;
  }
  return invoke<void>("delete_artifact", { id });
}

export async function listArtifactVersions(artifact_id: string): Promise<ArtifactVersion[]> {
  if (!isTauri()) return [...(mockVersions.get(artifact_id) ?? [])];
  return invoke<ArtifactVersion[]>("list_artifact_versions", { artifactId: artifact_id });
}

export async function restoreArtifactVersion(artifact_id: string, version_id: string): Promise<Artifact> {
  if (!isTauri()) {
    const idx = mockArtifacts.findIndex((a) => a.id === artifact_id);
    if (idx === -1) throw new Error(`artifact not found: ${artifact_id}`);
    const version = (mockVersions.get(artifact_id) ?? []).find((v) => v.id === version_id);
    if (!version) throw new Error(`artifact version not found: ${version_id}`);
    const updated = { ...mockArtifacts[idx], content_json: version.content_json, updated_at: new Date().toISOString() };
    mockArtifacts[idx] = updated;
    return updated;
  }
  return invoke<Artifact>("restore_artifact_version", {
    artifactId: artifact_id,
    versionId: version_id,
  });
}

export async function listArtifactComments(artifact_id: string): Promise<ArtifactComment[]> {
  if (!isTauri()) return [...(mockComments.get(artifact_id) ?? [])];
  return invoke<ArtifactComment[]>("list_artifact_comments", { artifactId: artifact_id });
}

export async function addArtifactComment(artifact_id: string, anchor_text: string, body: string, author?: string | null): Promise<ArtifactComment> {
  if (!isTauri()) {
    const comment: ArtifactComment = { id: uid(), artifact_id, anchor_text, body, author: author?.trim() ? author.trim() : "You", resolved: false, created_at: new Date().toISOString() };
    const list = mockComments.get(artifact_id) ?? [];
    list.push(comment);
    mockComments.set(artifact_id, list);
    return comment;
  }
  return invoke<ArtifactComment>("add_artifact_comment", {
    artifactId: artifact_id,
    anchorText: anchor_text,
    body,
    author: author ?? null,
  });
}

export async function resolveArtifactComment(comment_id: string, resolved: boolean): Promise<ArtifactComment> {
  if (!isTauri()) {
    for (const list of mockComments.values()) {
      const found = list.find((c) => c.id === comment_id);
      if (found) { found.resolved = resolved; return { ...found }; }
    }
    throw new Error(`comment not found: ${comment_id}`);
  }
  return invoke<ArtifactComment>("resolve_artifact_comment", { commentId: comment_id, resolved });
}

export async function deleteArtifactComment(comment_id: string): Promise<void> {
  if (!isTauri()) {
    for (const [key, list] of mockComments.entries()) {
      mockComments.set(key, list.filter((c) => c.id !== comment_id));
    }
    return;
  }
  return invoke<void>("delete_artifact_comment", { commentId: comment_id });
}

export type ExportFormat = "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf";

export async function exportArtifact(artifact_id: string, format: ExportFormat, output_path?: string | null): Promise<ExportResult> {
  if (!isTauri()) {
    return { path: `mock-export/${artifact_id}.${format}`, format, bytes_written: 0, engine: "mock-browser-fallback" };
  }
  return invoke<ExportResult>("export_artifact", {
    artifactId: artifact_id,
    format,
    outputPath: output_path ?? null,
  });
}

export async function exportAndOpenArtifact(id: string, format: "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" | "pdf"): Promise<ExportResult> {
  if (!isTauri()) {
    return { path: `mock-export/${id}.${format}`, format, bytes_written: 0, engine: "mock-browser-fallback" };
  }
  return invoke<ExportResult>("export_and_open_artifact", { id, format });
}

export async function openPathInDefaultApp(path: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("open_path_in_default_app", { path });
}

/**
 * Hand a sanitized http(s) URL to the OS default browser. The native command
 * re-validates the scheme and rejects embedded credentials; the browser
 * fallback keeps the Vite preview usable.
 */
export async function openExternalUrl(url: string): Promise<void> {
  if (!isTauri()) {
    window.open(url, "_blank", "noopener,noreferrer");
    return;
  }
  return invoke<void>("open_external_url", { url });
}

export async function streamDocDraft(artifact_id: string, prompt: string): Promise<void> {
  if (!isTauri()) throw new Error("doc streaming requires the desktop backend");
  return invoke<void>("stream_doc_draft", { artifactId: artifact_id, prompt });
}

/**
 * Subscribe to `doc://stream` events. Returns an unsubscribe function.
 * In browser fallback mode this is a no-op that returns an empty unsub.
 */
export async function onDocStream(cb: (event: DocStreamEvent) => void): Promise<() => void> {
  if (!isTauri()) return () => {};
  const unlisten = await tauriListen<DocStreamEvent>("doc://stream", (e) => cb(e.payload));
  return unlisten;
}
