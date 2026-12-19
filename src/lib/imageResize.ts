/**
 * Local, canvas-based image resizing so an oversized image can be shrunk
 * under the chat image limit (4 MiB, mirroring the backend
 * `MAX_IMAGE_BYTES` in `src-tauri/src/knowledge/mod.rs`) without ever
 * uploading or reading the file into a base64 payload first.
 *
 * Dependency-free by design: `scripts/test-frontend-props.mjs` transpiles
 * this module standalone, so it must not import sibling modules. The pure
 * planning helpers (`isOversizedImage`, `computeResizeDimensions`,
 * `resizedFilename`) are unit-testable in Node; the canvas path only runs
 * in the browser and throws a clear error elsewhere.
 */

/** Chat image payload limit: 4 MiB (backend `MAX_IMAGE_BYTES`). */
export const IMAGE_MAX_BYTES = 4 * 1024 * 1024;

export interface ImageFileLike {
  name: string;
  size: number;
  type?: string;
}

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp"]);

export function imageExtensionOf(filename: string): string {
  const ext = filename.split(".").pop()?.toLowerCase().trim() ?? "";
  return ext === "jpeg" ? "jpg" : ext;
}

export function isImageFileLike(file: ImageFileLike): boolean {
  if (file.type && file.type.toLowerCase().startsWith("image/")) {
    // GIF/BMP/TIFF/SVG/HEIC are images the chat extractor cannot ingest;
    // only the backend-supported raster formats count as attachable here.
    const subtype = file.type.toLowerCase().slice("image/".length);
    return subtype === "png" || subtype === "jpeg" || subtype === "jpg" || subtype === "webp";
  }
  return IMAGE_EXTENSIONS.has(imageExtensionOf(file.name));
}

/** True when an image file exceeds the 4 MiB chat limit (checked from `File.size`, before any read). */
export function isOversizedImage(
  file: ImageFileLike,
  limitBytes: number = IMAGE_MAX_BYTES,
): boolean {
  return isImageFileLike(file) && file.size > limitBytes;
}

/** Largest dimension ladder tried when shrinking an oversized image. */
export const RESIZE_MAX_DIMENSIONS = [2048, 1600, 1280, 1024, 800, 640, 480];

/**
 * Scale `width`/`height` so the longest side fits `maxDimension`, never
 * upscaling. Pure arithmetic — deterministic in tests.
 */
export function computeResizeDimensions(
  width: number,
  height: number,
  maxDimension: number,
): { width: number; height: number } {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  const longest = Math.max(w, h);
  if (!Number.isFinite(maxDimension) || maxDimension <= 0 || longest <= maxDimension) {
    return { width: w, height: h };
  }
  const scale = maxDimension / longest;
  return {
    width: Math.max(1, Math.round(w * scale)),
    height: Math.max(1, Math.round(h * scale)),
  };
}

/** Original filename stem is preserved; only a `-resized` suffix is added. */
export function resizedFilename(filename: string, mimeType?: string): string {
  const stem = filename.replace(/\.[^.]+$/, "").trim() || "image";
  let ext = imageExtensionOf(filename) || "jpg";
  if (mimeType === "image/jpeg") ext = "jpg";
  if (mimeType === "image/png") ext = "png";
  if (mimeType === "image/webp") ext = "webp";
  return `${stem}-resized.${ext}`;
}

export interface ResizeOptions {
  /** Byte limit for the resized result (default {@link IMAGE_MAX_BYTES}). */
  limitBytes?: number;
  /** Longest-side ladder (default {@link RESIZE_MAX_DIMENSIONS}). */
  maxDimensions?: number[];
}

/**
 * Resize an image file locally (canvas) until its encoded size fits the
 * limit. PNG screenshots keep PNG when they already fit at some step;
 * otherwise JPEG (quality 0.85, stepping down) is used because it shrinks
 * photos far more effectively. Returns a new `File` with the original
 * filename stem preserved.
 *
 * Throws a plain `Error` with a user-facing message when the image cannot
 * be decoded, the canvas API is unavailable, or even the smallest step
 * still exceeds the limit — callers must keep that error visible and
 * never present the original oversized image as ready.
 */
export async function resizeImageFileToLimit(
  file: File,
  options: ResizeOptions = {},
): Promise<File> {
  const limit = options.limitBytes ?? IMAGE_MAX_BYTES;
  if (typeof document === "undefined" || typeof createImageBitmap === "undefined") {
    throw new Error(
      `Could not resize ${file.name} locally: image resizing is not available in this environment. ` +
        "Resize or compress the image yourself (under 4 MiB) and attach it again.",
    );
  }
  const ladder = options.maxDimensions ?? RESIZE_MAX_DIMENSIONS;

  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error(
      `Could not read ${file.name} as an image — it may be corrupt or in an unsupported format. ` +
        "Re-export it as PNG, JPG or WebP (under 4 MiB) and try again.",
    );
  }

  try {
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d");
    if (!context) {
      throw new Error(`Could not resize ${file.name}: the canvas is unavailable in this browser.`);
    }
    const encode = (mimeType: string, quality?: number): Promise<Blob | null> =>
      new Promise((resolve) => canvas.toBlob(resolve, mimeType, quality));

    let smallest: File | null = null;
    for (const maxDimension of ladder) {
      const { width, height } = computeResizeDimensions(bitmap.width, bitmap.height, maxDimension);
      canvas.width = width;
      canvas.height = height;
      context.fillStyle = "#ffffff";
      context.fillRect(0, 0, width, height);
      context.drawImage(bitmap, 0, 0, width, height);

      // Prefer the source format first (keeps PNG screenshots crisp);
      // fall through to JPEG quality steps when it stays too large.
      const attempts: Array<{ mimeType: string; quality?: number }> =
        file.type === "image/png"
          ? [
              { mimeType: "image/png" },
              { mimeType: "image/jpeg", quality: 0.85 },
              { mimeType: "image/jpeg", quality: 0.7 },
            ]
          : [
              { mimeType: "image/jpeg", quality: 0.85 },
              { mimeType: "image/jpeg", quality: 0.7 },
              { mimeType: "image/webp", quality: 0.75 },
            ];
      for (const attempt of attempts) {
        const blob = await encode(attempt.mimeType, attempt.quality);
        if (!blob) continue;
        const candidate = new File([blob], resizedFilename(file.name, attempt.mimeType), {
          type: attempt.mimeType,
          lastModified: file.lastModified,
        });
        if (candidate.size <= limit) return candidate;
        if (!smallest || candidate.size < smallest.size) smallest = candidate;
      }
    }
    throw new Error(
      `Could not resize ${file.name} under the 4 MiB image limit even at the smallest size` +
        (smallest ? ` (smallest attempt was ${smallest.size} bytes)` : "") +
        ". Crop or compress the image yourself and try again.",
    );
  } finally {
    bitmap.close();
  }
}
