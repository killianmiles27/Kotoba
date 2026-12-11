import React, { useEffect, useId, useMemo, useState } from "react";
import mermaid from "mermaid";
import { useKotobaStore } from "../../lib/store";
import { mermaidKindLabel } from "./useOnScreen";

/* Mermaid lives behind `React.lazy` in WidgetRenderer. Importing this module
   is what pulls `vendor-mermaid` (≈1.45 MB gzip), so it must stay free of
   side effects beyond the helpers below; nothing renders until a diagram
   block is actually about to draw. */

/* Mermaid writes plain SVG attributes, which cannot resolve CSS custom
   properties. Read the live tokens once per render and pass real colors so the
   diagram inherits the exact Apsis void / planetary studio palette.
   SAFE_FALLBACK only guards the impossible case of pre-CSS computed styles. */
const MERMAID_TOKEN_KEYS = [
  "--surface-solid",
  "--surface-2",
  "--border",
  "--border-strong",
  "--ink",
  "--ink-secondary",
  "--muted",
  "--presence",
  "--studio-doc",
  "--studio-slides",
  "--studio-sheet",
  "--studio-design",
  "--studio-whiteboard",
  "--font-ui",
] as const;

const SAFE_FALLBACK: Record<string, string> = {
  "--surface-solid": "#0d1020",
  "--surface-2": "#12182e",
  "--border": "#1c2440",
  "--border-strong": "#2f3e6b",
  "--ink": "#ecf2ff",
  "--ink-secondary": "#a8b9dc",
  "--muted": "#7688b0",
  "--presence": "#b982f6",
  "--studio-doc": "#8fb3ff",
  "--studio-slides": "#f2a37a",
  "--studio-sheet": "#7fd1b9",
  "--studio-design": "#e58fd0",
  "--studio-whiteboard": "#e8d48a",
  "--font-ui": "Golos Text, Segoe UI, sans-serif",
};

function readTokens(): Record<string, string> {
  const resolved: Record<string, string> = { ...SAFE_FALLBACK };
  if (typeof window === "undefined") return resolved;
  const styles = window.getComputedStyle(document.documentElement);
  for (const key of MERMAID_TOKEN_KEYS) {
    const value = styles.getPropertyValue(key).trim();
    if (value) resolved[key] = value;
  }
  return resolved;
}

function mermaidPalette(colorMode: string) {
  const t = readTokens();
  return {
    dark: colorMode !== "light",
    background: t["--surface-solid"],
    surface: t["--surface-2"],
    border: t["--border"],
    borderStrong: t["--border-strong"],
    ink: t["--ink"],
    inkSecondary: t["--ink-secondary"],
    presence: t["--presence"],
    font: t["--font-ui"],
    doc: t["--studio-doc"],
    slides: t["--studio-slides"],
    sheet: t["--studio-sheet"],
    design: t["--studio-design"],
    whiteboard: t["--studio-whiteboard"],
  };
}

/* Mermaid config is global module state, so it is applied immediately before
   every render instead of once at startup: the theme depends on the reader's
   colour mode, which can change after the first diagram. */
function applyMermaidConfig(colorMode: string) {
  const p = mermaidPalette(colorMode);
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    suppressErrorRendering: true,
    theme: "base",
    fontFamily: p.font,
    themeVariables: {
      darkMode: p.dark,
      background: p.background,
      mainBkg: p.surface,
      primaryColor: p.surface,
      primaryBorderColor: p.borderStrong,
      primaryTextColor: p.ink,
      secondaryColor: p.sheet,
      tertiaryColor: p.whiteboard,
      lineColor: p.borderStrong,
      textColor: p.inkSecondary,
      nodeBorder: p.borderStrong,
      clusterBkg: p.background,
      clusterBorder: p.border,
      titleColor: p.ink,
      edgeLabelBackground: p.background,
      nodeTextColor: p.ink,
      labelBackground: p.background,
      noteBkgColor: p.presence,
      noteBorderColor: p.borderStrong,
      noteTextColor: p.ink,
      activationBkgColor: p.sheet,
      activationBorderColor: p.borderStrong,
      sequenceNumberColor: p.ink,
      actorBkg: p.surface,
      actorBorder: p.borderStrong,
      actorTextColor: p.ink,
      actorLineColor: p.borderStrong,
      signalColor: p.inkSecondary,
      signalTextColor: p.inkSecondary,
      labelBoxBkgColor: p.surface,
      labelBoxBorderColor: p.borderStrong,
      labelTextColor: p.ink,
      loopTextColor: p.inkSecondary,
      sectionBkgColor: p.background,
      altSectionBkgColor: p.surface,
      gridColor: p.border,
      classText: p.ink,
      cScale0: p.doc,
      cScale1: p.sheet,
      cScale2: p.slides,
      cScale3: p.design,
      cScale4: p.whiteboard,
      fontSize: "13px",
    },
    // htmlLabels:false keeps labels as SVG text (no foreignObject HTML), so
    // a diagram can never inject markup into the app document.
    flowchart: { curve: "basis", padding: 12, htmlLabels: false, useMaxWidth: true },
    sequence: { useMaxWidth: true, mirrorActors: false, actorMargin: 44 },
  });
}

/* No SVG cache: Mermaid embeds generated element ids (markers, clip paths,
   sequence actor and class counters) that are only unique per render call, so
   reusing a finished SVG in a second block would duplicate ids in the DOM.
   The lazy chunk boundary already delivers the win that matters here — the
   library is not downloaded or parsed until a diagram is on screen. */
async function renderDiagram(code: string, colorMode: string, renderId: string): Promise<string> {
  applyMermaidConfig(colorMode);
  const { svg } = await mermaid.render(renderId, code);
  return svg;
}

const SVG_ROOT_TAG = /<svg\b[^>]*>/i;

function dimensionsFromViewBox(value: string | null): { width: number; height: number } | null {
  if (!value) return null;
  const parts = value.trim().split(/[\s,]+/).map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isFinite(n))) return null;
  const width = Math.round(parts[2]);
  const height = Math.round(parts[3]);
  if (width < 1 || height < 1) return null;
  return { width, height };
}

function rootAttribute(tag: string, name: string): string | null {
  const match = new RegExp(`\\b${name}\\s*=\\s*"([^"]*)"`, "i").exec(tag);
  return match ? match[1] : null;
}

/* Mermaid emits `width="100%"` plus a viewBox; a replaced element fed that SVG
   falls back to the 300x150 default box. Rewrite the root start tag with the
   intrinsic pixel size from the viewBox (and guarantee the SVG namespace) so
   the <img> below has a deterministic size of its own, then let `max-width:
   100%` scale it down to the block width at full vector resolution. */
function prepareSvgForImage(svg: string): string | null {
  const root = SVG_ROOT_TAG.exec(svg);
  if (!root) return null;
  const tag = root[0];
  let geometry = dimensionsFromViewBox(rootAttribute(tag, "viewBox"));
  if (!geometry) {
    const width = Number.parseFloat(rootAttribute(tag, "width") ?? "");
    const height = Number.parseFloat(rootAttribute(tag, "height") ?? "");
    if (Number.isFinite(width) && Number.isFinite(height) && width >= 1 && height >= 1) {
      geometry = { width: Math.round(width), height: Math.round(height) };
    }
  }
  let rebuilt = tag.replace(/\s(?:width|height)\s*=\s*"[^"]*"/gi, "").replace(/^<svg\b/i, "<svg");
  const attributes: string[] = [];
  if (!/\bxmlns\s*=/i.test(rebuilt)) attributes.push('xmlns="http://www.w3.org/2000/svg"');
  if (geometry) attributes.push(`width="${geometry.width}"`, `height="${geometry.height}"`);
  if (attributes.length > 0) rebuilt = rebuilt.replace(/^<svg/i, `<svg ${attributes.join(" ")}`);
  // Function replacement: the tag can contain `$` sequences that a string
  // replacement would interpret as patterns and corrupt the SVG.
  return svg.replace(tag, () => rebuilt);
}

/* The rendered diagram never becomes markup in this document. It is packed
   into an SVG image blob and handed to the browser as a replaced element
   (<img src=blob:…>), which is its own inert browsing context: scripts,
   event-handler attributes, and nested HTML in the image cannot run, and it
   cannot reach this document's DOM, cookies, or CSS. CSP allows `img-src
   blob:` for exactly this; nothing else in the app inserts diagram markup. */
function svgToIsolatedImageUrl(svg: string): string | null {
  if (!svg.trim()) return null;
  if (typeof URL === "undefined" || typeof URL.createObjectURL !== "function") return null;
  const prepared = prepareSvgForImage(svg);
  if (!prepared) return null;
  const blob = new Blob([prepared], { type: "image/svg+xml;charset=utf-8" });
  return URL.createObjectURL(blob);
}

async function renderDiagramImageUrl(
  code: string,
  colorMode: string,
  renderId: string,
): Promise<string> {
  const url = svgToIsolatedImageUrl(await renderDiagram(code, colorMode, renderId));
  if (!url) throw new Error("rendered diagram could not be isolated for display");
  return url;
}

const DiagramCanvas: React.FC<{ code: string; colorMode: string }> = ({ code, colorMode }) => {
  const uid = useId().replace(/:/g, "");
  const [imageUrl, setImageUrl] = useState<string>("");
  const [failed, setFailed] = useState(false);
  const kind = useMemo(() => mermaidKindLabel(code), [code]);

  useEffect(() => {
    let active = true;
    setFailed(false);
    renderDiagramImageUrl(code, colorMode, `kotoba-mmd-${uid}`)
      .then((next) => {
        if (!active) {
          // Superseded or unmounted before the blob landed: free it here since
          // no effect will ever own this URL.
          URL.revokeObjectURL(next);
          return;
        }
        setImageUrl(next);
        setFailed(false);
      })
      .catch(() => {
        if (!active) return;
        setImageUrl("");
        setFailed(true);
      });
    return () => {
      active = false;
    };
  }, [code, uid, colorMode]);

  // Blob lifecycle: the URL currently on screen is revoked by this cleanup the
  // moment it is replaced (React runs it after the new one is committed) and on
  // unmount, so a stream of re-renders never leaks blobs.
  useEffect(() => {
    if (!imageUrl) return undefined;
    return () => URL.revokeObjectURL(imageUrl);
  }, [imageUrl]);

  if (!imageUrl) {
    return (
      <div
        className="my-[16px] overflow-hidden rounded-[10px]"
        style={{
          backgroundColor: "var(--code-bg)",
          border: `1px solid ${failed ? "var(--danger)" : "var(--border)"}`,
        }}
      >
        <div
          className="flex h-[30px] items-center gap-[7px] px-[12px]"
          style={{
            backgroundColor: "var(--surface-solid)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <span
            className="h-[2px] w-[12px] rounded-full"
            style={{ backgroundColor: "var(--studio-design)" }}
            aria-hidden="true"
          />
          <span
            className="font-mono-code text-[10.5px] leading-[14px] uppercase tracking-[0.08em]"
            style={{ color: failed ? "var(--danger)" : "var(--muted)" }}
          >
            {failed ? "diagram source" : "rendering diagram"}
          </span>
        </div>
        <pre className="font-mono-code overflow-x-auto p-[12px] text-[12.5px] leading-[19px]">
          {code}
        </pre>
      </div>
    );
  }

  return (
    <figure
      className="my-[16px] m-0 overflow-hidden rounded-[10px]"
      style={{
        backgroundColor: "var(--surface-solid)",
        border: "1px solid var(--border)",
        boxShadow: "var(--shadow-sheet)",
      }}
    >
      <div
        className="flex h-[30px] items-center gap-[7px] px-[12px]"
        style={{ borderBottom: "1px solid var(--border)" }}
      >
        <span
          className="h-[2px] w-[12px] rounded-full"
          style={{ backgroundColor: "var(--studio-design)" }}
          aria-hidden="true"
        />
        <span
          className="font-mono-code text-[10.5px] leading-[14px] uppercase tracking-[0.08em]"
          style={{ color: "var(--muted)" }}
        >
          diagram
        </span>
        <span
          className="font-mono-code ml-auto text-[10px] leading-[14px] uppercase tracking-[0.08em]"
          style={{ color: "var(--muted)" }}
          aria-hidden="true"
        >
          {kind}
        </span>
      </div>
      {/* Isolated SVG image, not inline SVG: the diagram renders at its own
          intrinsic size and shrinks to the block width without touching the
          app document. */}
      <div className="ap-mermaid overflow-x-auto px-[14px] py-[12px]">
        <img
          className="ap-mermaid-image block h-auto max-w-full"
          src={imageUrl}
          alt={kind === "diagram" ? "Mermaid diagram" : `Mermaid ${kind} diagram`}
          draggable={false}
          decoding="async"
        />
      </div>
    </figure>
  );
};

/** Loaded by `WidgetRenderer`'s lazy boundary; owns the store subscription so
    the module itself has no import-time side effects. */
export const MermaidBlockBody: React.FC<{ code: string }> = ({ code }) => {
  const colorMode = useKotobaStore((s) => s.colorMode);
  return <DiagramCanvas code={code} colorMode={colorMode ?? "dark"} />;
};
MermaidBlockBody.displayName = "MermaidBlockBody";
