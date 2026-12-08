/**
 * Provider / model / Local AI domain: provider CRUD and OAuth, model sync,
 * settings and secrets, the updater, and the built-in Local AI state machine.
 * Browser-fallback state lives here so Settings can be previewed without a
 * Rust backend.
 */
import { listen as tauriListen } from "@tauri-apps/api/event";
import type {
  AddProviderInput,
  LocalAiProgressEvent,
  LocalAiStatus,
  LocalProviderProbe,
  Model,
  Provider,
  UpdateInfo,
} from "../types";
import { invoke, isTauri, uid } from "./core";

// Browser-fallback settings. Wren (warm ivory paper, light mode) is the
// product default, so the preview matches a fresh install.
let mockSettings: Record<string, string> = { theme: "wren", colorMode: "light" };
const mockSecrets = new Set<string>();
const mockProviders: Provider[] = [];
const mockModels: Model[] = [];

/** Browser-preview model row for the built-in Local AI (see `local_ai` below). */
const MOCK_LOCAL_AI_MODEL: Model = {
  id: "local-ai-model",
  provider_id: "local-ai",
  model_id: "local-ai",
  display_name: "Local AI",
  context_window: 32768,
  capabilities: "chat",
  enabled: true,
  is_recommended: true,
};

/** Snapshot of browser-fallback settings for the app bootstrap. */
export function getMockSettingsSnapshot(): Record<string, string> {
  return { ...mockSettings };
}

export async function getSettings(): Promise<Record<string, string>> {
  if (!isTauri()) return { ...mockSettings };
  return invoke<Record<string, string>>("get_settings");
}

export async function setSetting(key: string, value: string): Promise<void> {
  if (!isTauri()) {
    mockSettings[key] = value;
    return;
  }
  return invoke<void>("set_setting", { key, value });
}

export async function saveSecret(key: string, value: string): Promise<void> {
  if (!isTauri()) {
    if (value) mockSecrets.add(key);
    return;
  }
  return invoke<void>("save_secret", { key, value });
}

export async function hasSecret(key: string): Promise<boolean> {
  if (!isTauri()) return mockSecrets.has(key);
  return invoke<boolean>("has_secret", { key });
}

export async function deleteSecret(key: string): Promise<void> {
  if (!isTauri()) {
    mockSecrets.delete(key);
    return;
  }
  return invoke<void>("delete_secret", { key });
}

export async function detectLocalProviders(): Promise<LocalProviderProbe> {
  if (!isTauri()) {
    return {
      ollama_detected: false,
      ollama_url: "http://127.0.0.1:11434",
      ollama_models: 0,
      strata_detected: false,
      strata_url: "http://127.0.0.1:8000",
    };
  }
  return invoke<LocalProviderProbe>("detect_local_providers");
}

export async function listProviders(): Promise<Provider[]> {
  if (!isTauri()) return [];
  return invoke<Provider[]>("list_providers");
}

export async function addProvider(input: AddProviderInput): Promise<Provider> {
  if (!isTauri()) throw new Error("providers require the desktop backend");
  return invoke<Provider>("add_provider", { input });
}

export interface UpdateProviderInput {
  id: string;
  name: string;
  base_url?: string | null;
  api_key?: string | null;
}

export async function updateProvider(input: UpdateProviderInput): Promise<Provider> {
  if (!isTauri()) {
    const idx = mockProviders.findIndex((p) => p.id === input.id);
    const now = new Date().toISOString();
    const updated: Provider = {
      ...(idx >= 0 ? mockProviders[idx] : {
        id: input.id,
        name: input.name,
        kind: "manual",
        base_url: input.base_url ?? null,
        enabled: true,
        created_at: now,
        updated_at: now,
      }),
      name: input.name,
      base_url: input.base_url ?? (idx >= 0 ? mockProviders[idx].base_url : null),
      updated_at: now,
    };
    if (idx >= 0) mockProviders[idx] = updated;
    else mockProviders.push(updated);
    return { ...updated };
  }
  return invoke<Provider>("update_provider", { input });
}

export async function deleteProvider(id: string): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("delete_provider", { id });
}

export async function validateAndSyncModels(provider_id: string): Promise<Model[]> {
  if (!isTauri()) {
    // Browser preview: let the built-in Local AI show a real, selectable model
    // once the mock setup finishes. Every other provider stays empty offline.
    if (provider_id === "local-ai") {
      if (!mockModels.some((m) => m.provider_id === "local-ai")) {
        mockModels.push({ ...MOCK_LOCAL_AI_MODEL });
      }
      return mockModels.filter((m) => m.provider_id === "local-ai").map((m) => ({ ...m }));
    }
    return [];
  }
  return invoke<Model[]>("validate_and_sync_models", { providerId: provider_id });
}

export async function setModelEnabled(model_id: string, enabled: boolean): Promise<Model> {
  if (!isTauri()) throw new Error("models require the desktop backend");
  return invoke<Model>("set_model_enabled", { modelId: model_id, enabled });
}

export async function bulkSetModelsEnabled(
  provider_id: string,
  mode: "all" | "none" | "recommended",
): Promise<Model[]> {
  if (!isTauri()) {
    const rows = mockModels.filter((m) => m.provider_id === provider_id);
    for (const row of rows) row.enabled = mode !== "none";
    return rows.map((m) => ({ ...m }));
  }
  return invoke<Model[]>("bulk_set_models_enabled", { providerId: provider_id, mode });
}

export async function addManualModel(
  providerId: string,
  modelId: string,
  displayName: string,
): Promise<Model> {
  if (!isTauri()) {
    const model: Model = {
      id: uid(),
      provider_id: providerId,
      model_id: modelId,
      display_name: displayName,
      context_window: null,
      capabilities: "",
      enabled: true,
      is_recommended: false,
    };
    mockModels.push(model);
    return { ...model };
  }
  return invoke<Model>("add_manual_model", {
    providerId,
    modelId,
    displayName,
  });
}

export async function startChatgptOauth(provider_name: string): Promise<Provider> {
  if (!isTauri()) throw new Error("oauth requires the desktop backend");
  return invoke<Provider>("start_chatgpt_oauth", { providerName: provider_name });
}

export async function startMistralVibeLogin(provider_name: string): Promise<Provider> {
  if (!isTauri()) {
    return {
      id: uid(),
      name: provider_name || "Mistral Vibe",
      kind: "mistral_vibe",
      base_url: "https://api.mistral.ai/v1",
      enabled: true,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
  }
  return invoke<Provider>("start_mistral_vibe_login", { providerName: provider_name });
}

/**
 * Check GitHub Releases for a newer stable Kotoba build. Browser fallback
 * reports no update so previews never prompt for one.
 */
export async function checkForUpdate(): Promise<UpdateInfo> {
  if (!isTauri()) {
    return {
      current_version: "0.0.0",
      latest_version: "0.0.0",
      update_available: false,
      release_notes: "",
      release_url: "",
      download_url: null,
      asset_name: null,
      published_at: null,
    };
  }
  return invoke<UpdateInfo>("check_for_update");
}

/**
 * Download the selected installer asset and launch it. Browser fallback is a
 * no-op that returns a mock confirmation.
 */
export interface UpdateProgressEvent {
  percent: number;
  downloaded_bytes: number;
  total_bytes: number;
  status: string;
}

export async function onUpdateProgress(
  handler: (event: UpdateProgressEvent) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<UpdateProgressEvent>("update://progress", (e) => {
    if (e.payload) handler(e.payload);
  });
}

export async function installUpdate(downloadUrl: string, assetName: string): Promise<string> {
  if (!isTauri()) return "Browser preview — no installer available";
  return invoke<string>("install_update", { downloadUrl, assetName });
}

// ---------------------------------------------------------------------------
// Built-in Local AI (`local_ai` backend commands)
// ---------------------------------------------------------------------------
//
// Backend contract (src-tauri):
//   get_local_ai_status   -> LocalAiStatus
//   setup_local_ai        -> LocalAiStatus (resolves once installed + running)
//   cancel_local_ai_setup -> void
//   start_local_ai        -> LocalAiStatus
//   stop_local_ai         -> LocalAiStatus
//   events: "local_ai://progress" (LocalAiProgressEvent)
//           "local_ai://status"   (LocalAiStatus)
//
// Browser fallback keeps a tiny state machine so the Vite preview shows the
// real download bar and the installed/idle states. Add `?localAi=installed`
// or `?localAi=unsupported` to preview those two states.

const LOCAL_AI_MOCK_TOTAL_BYTES = Math.round(11 * 1024 ** 3);

function mockLocalAiVariant(): string | null {
  if (typeof window === "undefined") return null;
  try {
    return new URLSearchParams(window.location.search).get("localAi");
  } catch {
    return null;
  }
}

const MOCK_LOCAL_AI_VARIANT = mockLocalAiVariant();
const MOCK_LOCAL_AI_ELIGIBLE = MOCK_LOCAL_AI_VARIANT !== "unsupported";

const mockLocalAi: LocalAiStatus = {
  hardware: {
    has_nvidia_gpu: MOCK_LOCAL_AI_ELIGIBLE,
    gpu_name: MOCK_LOCAL_AI_ELIGIBLE ? "NVIDIA GeForce RTX 4070" : null,
    vram_mib: MOCK_LOCAL_AI_ELIGIBLE ? 12288 : 4096,
    eligible: MOCK_LOCAL_AI_ELIGIBLE,
    recommended_profile: "balanced",
    reason: MOCK_LOCAL_AI_ELIGIBLE
      ? null
      : "This computer doesn't have an NVIDIA graphics card with 10 GB of memory.",
  },
  installed: MOCK_LOCAL_AI_VARIANT === "installed",
  running: false,
  starting: false,
  downloading: false,
  provider_id: MOCK_LOCAL_AI_VARIANT === "installed" ? "local-ai" : null,
  model_id: MOCK_LOCAL_AI_VARIANT === "installed" ? "local-ai-model" : null,
  total_size_gb: 11,
  reused_existing: false,
};

const mockLocalAiProgressSubs = new Set<(ev: LocalAiProgressEvent) => void>();
const mockLocalAiStatusSubs = new Set<(status: LocalAiStatus) => void>();
let mockLocalAiTicker: number | null = null;
let mockLocalAiFinish: ((status: LocalAiStatus) => void) | null = null;
let mockLocalAiPercent = 0;

function snapshotLocalAiStatus(): LocalAiStatus {
  return { ...mockLocalAi, hardware: { ...mockLocalAi.hardware } };
}

function emitLocalAiStatus(): void {
  const snapshot = snapshotLocalAiStatus();
  for (const cb of [...mockLocalAiStatusSubs]) cb(snapshot);
}

function emitLocalAiProgress(ev: LocalAiProgressEvent): void {
  for (const cb of [...mockLocalAiProgressSubs]) cb(ev);
}

function clearMockLocalAiTicker(): void {
  if (mockLocalAiTicker !== null && typeof window !== "undefined") {
    window.clearInterval(mockLocalAiTicker);
  }
  mockLocalAiTicker = null;
}

function resolveMockLocalAiFinish(): void {
  const finish = mockLocalAiFinish;
  mockLocalAiFinish = null;
  finish?.(snapshotLocalAiStatus());
}

/** Reads the current built-in Local AI state. Browser fallback is a fake PC. */
export async function getLocalAiStatus(): Promise<LocalAiStatus> {
  if (!isTauri()) return snapshotLocalAiStatus();
  return invoke<LocalAiStatus>("get_local_ai_status");
}

/**
 * Download + install the built-in model, then start it. Resolves with the
 * final status; progress arrives on `local_ai://progress` meanwhile.
 */
export async function setupLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) return mockSetupLocalAi();
  return invoke<LocalAiStatus>("setup_local_ai");
}

export async function rollbackLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) return snapshotLocalAiStatus();
  return invoke<LocalAiStatus>("rollback_local_ai");
}

/** Stop an in-flight download/install. Already-downloaded bytes are kept. */
export async function cancelLocalAiSetup(): Promise<void> {
  if (!isTauri()) {
    clearMockLocalAiTicker();
    mockLocalAi.downloading = false;
    mockLocalAiPercent = 0;
    emitLocalAiProgress({
      stage: "cancelled",
      label: "Setup cancelled",
      percent: 0,
      downloaded_bytes: 0,
      total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
      speed_mbps: 0,
      done: false,
      error: null,
    });
    emitLocalAiStatus();
    resolveMockLocalAiFinish();
    return;
  }
  return invoke<void>("cancel_local_ai_setup");
}

/** Wake the local server (it also wakes itself on the first chat message). */
export async function startLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) return mockStartLocalAi();
  return invoke<LocalAiStatus>("start_local_ai");
}

/** Put the local server to sleep now, freeing its memory. */
export async function stopLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) {
    mockLocalAi.running = false;
    mockLocalAi.starting = false;
    emitLocalAiStatus();
    return snapshotLocalAiStatus();
  }
  return invoke<LocalAiStatus>("stop_local_ai");
}

/** Stop Local AI, unregister its provider, and delete its ~11 GB local directory. */
export async function uninstallLocalAi(): Promise<LocalAiStatus> {
  if (!isTauri()) {
    mockLocalAi.installed = false;
    mockLocalAi.running = false;
    mockLocalAi.starting = false;
    mockLocalAi.downloading = false;
    mockLocalAi.provider_id = null;
    mockLocalAi.model_id = null;
    emitLocalAiStatus();
    return snapshotLocalAiStatus();
  }
  return invoke<LocalAiStatus>("uninstall_local_ai");
}

/**
 * Subscribe to download progress. Returns an unsubscribe function.
 * In browser fallback mode the mock setup emits real progress events.
 */
export async function onLocalAiProgress(
  cb: (ev: LocalAiProgressEvent) => void,
): Promise<() => void> {
  if (!isTauri()) {
    mockLocalAiProgressSubs.add(cb);
    return () => {
      mockLocalAiProgressSubs.delete(cb);
    };
  }
  const unlisten = await tauriListen<LocalAiProgressEvent>("local_ai://progress", (e) =>
    cb(e.payload),
  );
  return unlisten;
}

/**
 * Subscribe to Local AI status changes (installed / running / starting).
 * Returns an unsubscribe function. In browser fallback mode the mock
 * state machine emits its own status updates.
 */
export async function onLocalAiStatus(
  cb: (status: LocalAiStatus) => void,
): Promise<() => void> {
  if (!isTauri()) {
    mockLocalAiStatusSubs.add(cb);
    return () => {
      mockLocalAiStatusSubs.delete(cb);
    };
  }
  const unlisten = await tauriListen<LocalAiStatus>("local_ai://status", (e) =>
    cb(e.payload),
  );
  return unlisten;
}

/** Browser-only fake download so the setup bar can be previewed and QA'd. */
function mockSetupLocalAi(): Promise<LocalAiStatus> {
  if (!MOCK_LOCAL_AI_ELIGIBLE) {
    return Promise.reject(
      new Error("This computer doesn't have a graphics card with enough memory for Local AI."),
    );
  }
  clearMockLocalAiTicker();
  resolveMockLocalAiFinish();
  if (mockLocalAi.installed) {
    mockLocalAi.starting = true;
    emitLocalAiStatus();
    return new Promise<LocalAiStatus>((resolve) => {
      mockLocalAiFinish = resolve;
      window.setTimeout(() => {
        mockLocalAi.starting = false;
        mockLocalAi.running = true;
        emitLocalAiStatus();
        resolveMockLocalAiFinish();
      }, 700);
    });
  }

  mockLocalAi.downloading = true;
  mockLocalAi.reused_existing = false;
  mockLocalAiPercent = 0;
  emitLocalAiStatus();
  emitLocalAiProgress({
    stage: "preparing",
    label: "Checking your PC…",
    percent: 0,
    downloaded_bytes: 0,
    total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
    speed_mbps: 0,
    done: false,
    error: null,
  });

  return new Promise<LocalAiStatus>((resolve) => {
    mockLocalAiFinish = resolve;
    mockLocalAiTicker = window.setInterval(() => {
      mockLocalAiPercent = Math.min(100, mockLocalAiPercent + 2.5);
      const percent = mockLocalAiPercent;
      const installing = percent >= 92;
      emitLocalAiProgress({
        stage: installing ? "installing" : "downloading",
        label: installing ? "Getting things ready…" : "Downloading your AI model…",
        percent,
        downloaded_bytes: Math.round((LOCAL_AI_MOCK_TOTAL_BYTES * percent) / 100),
        total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
        speed_mbps: installing ? 0 : 128.4,
        done: false,
        error: null,
      });

      if (percent >= 100) {
        clearMockLocalAiTicker();
        mockLocalAi.downloading = false;
        mockLocalAi.starting = true;
        emitLocalAiStatus();
        emitLocalAiProgress({
          stage: "starting",
          label: "Waking up your AI…",
          percent: 100,
          downloaded_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
          total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
          speed_mbps: 0,
          done: false,
          error: null,
        });
        window.setTimeout(() => {
          mockLocalAi.installed = true;
          mockLocalAi.starting = false;
          mockLocalAi.running = true;
          mockLocalAi.provider_id = "local-ai";
          mockLocalAi.model_id = "local-ai-model";
          emitLocalAiStatus();
          emitLocalAiProgress({
            stage: "ready",
            label: "Local AI is ready",
            percent: 100,
            downloaded_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
            total_bytes: LOCAL_AI_MOCK_TOTAL_BYTES,
            speed_mbps: 0,
            done: true,
            error: null,
          });
          resolveMockLocalAiFinish();
        }, 900);
      }
    }, 140);
  });
}

/** Browser-only fake wake-up so the Settings status pill can be previewed. */
function mockStartLocalAi(): Promise<LocalAiStatus> {
  if (!mockLocalAi.installed) {
    return Promise.reject(new Error("Set up Local AI first."));
  }
  clearMockLocalAiTicker();
  resolveMockLocalAiFinish();
  mockLocalAi.starting = true;
  emitLocalAiStatus();
  return new Promise<LocalAiStatus>((resolve) => {
    mockLocalAiFinish = resolve;
    window.setTimeout(() => {
      mockLocalAi.starting = false;
      mockLocalAi.running = true;
      emitLocalAiStatus();
      resolveMockLocalAiFinish();
    }, 700);
  });
}
