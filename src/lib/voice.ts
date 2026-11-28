/**
 * Lightweight local-first voice dictation engine — zero heavy dependencies.
 *
 * Primary path (instant, on-device): browser / WebView2 `SpeechRecognition`
 * (`webkitSpeechRecognition` on Chromium) with `continuous` + `interimResults`
 * so the composer gets a live transcript stream while the user speaks.
 *
 * Live level meter (both paths): `getUserMedia({ audio: true })` +
 * `AudioContext` + `AnalyserNode`, computing a normalized RMS level (0..1)
 * and delivering it through an `onLevel` rAF callback so the composer can
 * animate a crisp live waveform while dictating.
 *
 * Fallback path (no SpeechRecognition): `MediaRecorder` captures
 * `audio/webm`; on stop the blob is converted to base64 and *returned to the
 * caller* (via `DictationResult.audioBase64`) for cloud transcription with
 * `transcribeAudio(base64, mimeType)` from `./ipc`.
 *
 * Lifecycle: `stop()` is idempotent and always stops recognition / recorder,
 * stops every `MediaStream` track, disconnects the analyser, and closes the
 * `AudioContext`. Callers must call `stop()` on unmount (HomeView does).
 */

/* ------------------------------------------------------------------ */
/* Public API                                                          */
/* ------------------------------------------------------------------ */

export type DictationMode = "speech-recognition" | "media-recorder" | "unsupported";

export interface DictationCallbacks {
  /** Live transcript: accumulated final text + current interim hypothesis. */
  onTranscript?: (finalText: string, interimText: string) => void;
  /** Normalized audio level, 0..1, delivered via rAF (~60 fps). */
  onLevel?: (level: number) => void;
  /** User-facing error message (e.g. microphone permission denied). */
  onError?: (message: string) => void;
}

export interface DictationResult {
  mode: DictationMode;
  /** Final transcript for the SpeechRecognition path; "" for recorder path. */
  transcript: string;
  /** Base64 audio (no data-URL prefix) for the recorder path; null otherwise. */
  audioBase64: string | null;
  /** MIME type of `audioBase64` (e.g. "audio/webm"); null when not recorded. */
  mimeType: string | null;
}

export interface DictationHandle {
  mode: DictationMode;
  /** Stop capture and release every resource. Safe to call more than once. */
  stop: () => Promise<DictationResult>;
}

export const MIC_DENIED_MESSAGE =
  "Microphone access was denied. Allow microphone access to use voice dictation.";
export const UNSUPPORTED_MESSAGE =
  "Voice dictation is not supported in this browser.";

/* ------------------------------------------------------------------ */
/* SpeechRecognition typings (not in the standard DOM lib)             */
/* ------------------------------------------------------------------ */

interface SRAlternative {
  transcript: string;
  confidence: number;
}

interface SRResultLike {
  isFinal: boolean;
  length: number;
  [index: number]: SRAlternative;
}

interface SRResultListLike {
  length: number;
  [index: number]: SRResultLike;
}

interface SpeechRecognitionEventLike {
  resultIndex: number;
  results: SRResultListLike;
}

interface SpeechRecognitionErrorEventLike {
  error: string;
  message?: string;
}

interface SpeechRecognitionLike {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((event: SpeechRecognitionEventLike) => void) | null;
  onerror: ((event: SpeechRecognitionErrorEventLike) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
  abort: () => void;
}

type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

function getSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  if (typeof window === "undefined") return null;
  const w = window as unknown as {
    SpeechRecognition?: SpeechRecognitionCtor;
    webkitSpeechRecognition?: SpeechRecognitionCtor;
  };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null;
}

/** True when the primary (on-device) dictation path is available. */
export function isSpeechRecognitionSupported(): boolean {
  return getSpeechRecognitionCtor() !== null;
}

function friendlyRecognitionError(error: string): string | null {
  switch (error) {
    case "not-allowed":
    case "service-not-allowed":
      return MIC_DENIED_MESSAGE;
    case "no-speech":
      // Silence — continuous mode restarts on `onend`; nothing to surface.
      return null;
    case "audio-capture":
      return "No microphone was found. Connect a microphone and try again.";
    case "network":
      return "Speech recognition needs a network connection in this browser.";
    default:
      return "Voice dictation stopped unexpectedly. Please try again.";
  }
}

/* ------------------------------------------------------------------ */
/* Live audio level meter (AudioContext + AnalyserNode RMS)            */
/* ------------------------------------------------------------------ */

interface LevelMeter {
  stop: () => Promise<void>;
}

function createAudioContextCtor(): (new () => AudioContext) | null {
  if (typeof window === "undefined") return null;
  const w = window as unknown as {
    AudioContext?: new () => AudioContext;
    webkitAudioContext?: new () => AudioContext;
  };
  return w.AudioContext ?? w.webkitAudioContext ?? null;
}

/**
 * Start RMS metering over an existing mic stream. Returns null (instead of
 * throwing) when WebAudio is unavailable — dictation must never be blocked
 * just because the waveform meter cannot run.
 */
function startLevelMeterFromStream(
  stream: MediaStream,
  onLevel: (level: number) => void,
): LevelMeter | null {
  const Ctor = createAudioContextCtor();
  if (!Ctor) return null;
  try {
    const ctx = new Ctor();
    const source = ctx.createMediaStreamSource(stream);
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 512;
    analyser.smoothingTimeConstant = 0.4;
    source.connect(analyser);

    const floatData = new Float32Array(analyser.fftSize);
    const byteData = new Uint8Array(analyser.fftSize);
    const useFloat = typeof analyser.getFloatTimeDomainData === "function";

    let rafId = 0;
    let stopped = false;
    let smoothed = 0;

    const tick = () => {
      if (stopped) return;
      let rms: number;
      if (useFloat) {
        analyser.getFloatTimeDomainData(floatData);
        let sum = 0;
        for (let i = 0; i < floatData.length; i += 1) sum += floatData[i] * floatData[i];
        rms = Math.sqrt(sum / floatData.length);
      } else {
        analyser.getByteTimeDomainData(byteData);
        let sum = 0;
        for (let i = 0; i < byteData.length; i += 1) {
          const v = (byteData[i] - 128) / 128;
          sum += v * v;
        }
        rms = Math.sqrt(sum / byteData.length);
      }
      // Speech RMS typically lands in 0.02..0.3; gain ×4 maps that onto 0..1.
      const level = Math.min(1, Math.max(0, rms * 4));
      // Fast attack, gentle decay — the waveform feels live but not jittery.
      smoothed = Math.max(level, smoothed * 0.82);
      onLevel(smoothed);
      rafId = window.requestAnimationFrame(tick);
    };
    rafId = window.requestAnimationFrame(tick);

    return {
      stop: async () => {
        if (stopped) return;
        stopped = true;
        window.cancelAnimationFrame(rafId);
        try {
          source.disconnect();
        } catch {
          // Already disconnected / context closed — safe to ignore.
        }
        stream.getTracks().forEach((t) => t.stop());
        try {
          await ctx.close();
        } catch {
          // Context may already be closed — safe to ignore.
        }
      },
    };
  } catch {
    return null;
  }
}

/* ------------------------------------------------------------------ */
/* Blob -> base64 helper (fallback path)                               */
/* ------------------------------------------------------------------ */

/** Convert a captured audio blob to bare base64 (data-URL prefix stripped). */
export function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("Could not read recorded audio."));
    reader.onload = () => {
      const dataUrl = String(reader.result ?? "");
      const comma = dataUrl.indexOf(",");
      resolve(comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl);
    };
    reader.readAsDataURL(blob);
  });
}

function pickRecorderMimeType(): string {
  const candidates = ["audio/webm;codecs=opus", "audio/webm", "audio/ogg;codecs=opus", ""];
  for (const mime of candidates) {
    if (!mime) return "";
    try {
      if (MediaRecorder.isTypeSupported(mime)) {
        return mime;
      }
    } catch {
      // Ignore probe failures and try the next candidate.
    }
  }
  return "audio/webm";
}

/* ------------------------------------------------------------------ */
/* Primary path: SpeechRecognition                                     */
/* ------------------------------------------------------------------ */

async function startSpeechRecognitionDictation(
  Ctor: SpeechRecognitionCtor,
  callbacks: DictationCallbacks,
): Promise<DictationHandle> {
  const onLevel = callbacks.onLevel ?? (() => {});
  const onTranscript = callbacks.onTranscript ?? (() => {});
  const onError = callbacks.onError ?? (() => {});

  // Best-effort meter: SR owns mic permission separately, so a meter failure
  // (or even a denied getUserMedia) must not block the transcript stream.
  let meter: LevelMeter | null = null;
  try {
    if (navigator.mediaDevices?.getUserMedia) {
      const meterStream = await navigator.mediaDevices.getUserMedia({ audio: true });
      meter = startLevelMeterFromStream(meterStream, onLevel);
      if (!meter) meterStream.getTracks().forEach((t) => t.stop());
    }
  } catch {
    meter = null;
  }

  const rec = new Ctor();
  rec.continuous = true;
  rec.interimResults = true;
  rec.lang = navigator.language || "en-US";

  const finalSegments: string[] = [];
  let stopped = false;
  let fatalError = false;

  rec.onresult = (event) => {
    let interim = "";
    for (let i = event.resultIndex; i < event.results.length; i += 1) {
      const result = event.results[i];
      const text = result[0]?.transcript ?? "";
      if (result.isFinal) {
        if (text.trim()) finalSegments.push(text.trim());
      } else {
        interim += text;
      }
    }
    onTranscript(finalSegments.join(" ").trim(), interim.trim());
  };

  rec.onerror = (event) => {
    const message = friendlyRecognitionError(event.error);
    if (message) {
      fatalError = true;
      onError(message);
    }
  };

  // Chromium stops `continuous` recognition on silence; restart until the
  // caller explicitly stops us (but never after a fatal error like a
  // permission denial — that would loop the permission prompt).
  rec.onend = () => {
    if (stopped || fatalError) return;
    try {
      rec.start();
    } catch {
      // Already started / shutting down — the next `onend` will reschedule.
    }
  };

  try {
    rec.start();
  } catch {
    // A previous instance may still be shutting down; `onend` restarts us.
  }

  let stopPromise: Promise<DictationResult> | null = null;
  const stop = (): Promise<DictationResult> => {
    if (stopPromise) return stopPromise;
    stopped = true;
    stopPromise = (async () => {
      onLevel(0);
      rec.onend = null;
      try {
        rec.stop();
      } catch {
        try {
          rec.abort();
        } catch {
          // Recognition was never started — nothing to abort.
        }
      }
      if (meter) await meter.stop();
      return {
        mode: "speech-recognition" as const,
        transcript: finalSegments.join(" ").trim(),
        audioBase64: null,
        mimeType: null,
      };
    })();
    return stopPromise;
  };

  return { mode: "speech-recognition", stop };
}

/* ------------------------------------------------------------------ */
/* Fallback path: MediaRecorder -> base64 (cloud transcribe)           */
/* ------------------------------------------------------------------ */

async function startRecorderDictation(
  callbacks: DictationCallbacks,
): Promise<DictationHandle> {
  const onLevel = callbacks.onLevel ?? (() => {});

  let stream: MediaStream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  } catch (err) {
    const name = err instanceof DOMException ? err.name : "";
    if (name === "NotAllowedError" || name === "SecurityError") {
      throw new Error(MIC_DENIED_MESSAGE);
    }
    if (name === "NotFoundError" || name === "OverconstrainedError") {
      throw new Error("No microphone was found. Connect a microphone and try again.");
    }
    throw new Error("Could not access the microphone. Please try again.");
  }

  const mimeType = pickRecorderMimeType();
  let recorder: MediaRecorder;
  try {
    recorder = mimeType ? new MediaRecorder(stream, { mimeType }) : new MediaRecorder(stream);
  } catch {
    stream.getTracks().forEach((t) => t.stop());
    throw new Error("Audio recording is not supported in this browser.");
  }

  const chunks: Blob[] = [];
  recorder.ondataavailable = (event) => {
    if (event.data && event.data.size > 0) chunks.push(event.data);
  };
  recorder.start();

  // Meter shares the recorder stream — the recorder must stop *before* the
  // tracks are released, which `stop()` below guarantees.
  const meter = startLevelMeterFromStream(stream, onLevel);

  let stopPromise: Promise<DictationResult> | null = null;
  const stop = (): Promise<DictationResult> => {
    if (stopPromise) return stopPromise;
    stopPromise = (async () => {
      onLevel(0);
      const blobPromise = new Promise<Blob>((resolve) => {
        recorder.onstop = () => resolve(new Blob(chunks, { type: mimeType || "audio/webm" }));
      });
      try {
        if (recorder.state !== "inactive") recorder.stop();
        else recorder.onstop?.(new Event("stop") as unknown as Event);
      } catch {
        // Recorder already stopped — resolve with whatever was captured.
      }
      let blob: Blob;
      try {
        blob = await blobPromise;
      } catch {
        blob = new Blob(chunks, { type: mimeType || "audio/webm" });
      }
      if (meter) await meter.stop();
      else stream.getTracks().forEach((t) => t.stop());
      const audioBase64 = blob.size > 0 ? await blobToBase64(blob) : null;
      return {
        mode: "media-recorder" as const,
        transcript: "",
        audioBase64,
        mimeType: mimeType || "audio/webm",
      };
    })();
    return stopPromise;
  };

  return { mode: "media-recorder", stop };
}

/* ------------------------------------------------------------------ */
/* Entry point                                                         */
/* ------------------------------------------------------------------ */

/**
 * Start dictation. Resolves with a handle whose `stop()` releases every
 * resource (recognition, recorder, mic tracks, AudioContext, rAF).
 * Rejects with a user-facing Error when no path can start (permission
 * denied, no microphone, unsupported browser).
 */
export async function startDictation(
  callbacks: DictationCallbacks = {},
): Promise<DictationHandle> {
  const Ctor = getSpeechRecognitionCtor();
  if (Ctor) return startSpeechRecognitionDictation(Ctor, callbacks);
  if (typeof MediaRecorder !== "undefined" && Boolean(navigator.mediaDevices)) {
    return startRecorderDictation(callbacks);
  }
  throw new Error(UNSUPPORTED_MESSAGE);
}
