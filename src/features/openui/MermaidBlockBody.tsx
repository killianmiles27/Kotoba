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
    securityLevel: "loose",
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
    flowchart: { curve: "basis", padding: 12, htmlLabels: true, useMaxWidth: true },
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

const DiagramCanvas: React.FC<{ code: string; colorMode: string }> = ({ code, colorMode }) => {
  const uid = useId().replace(/:/g, "");
  const [svg, setSvg] = useState<string>("");
  const [failed, setFailed] = useState(false);
  const kind = useMemo(() => mermaidKindLabel(code), [code]);

  useEffect(() => {
    let active = true;
    setFailed(false);
    renderDiagram(code, colorMode, `kotoba-mmd-${uid}`)
      .then((next) => {
        if (!active) return;
        setSvg(next);
        setFailed(false);
      })
      .catch(() => {
        if (!active) return;
        setSvg("");
        setFailed(true);
      });
    return () => {
      active = false;
    };
  }, [code, uid, colorMode]);

  if (!svg) {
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
      {/* Scoped overrides: diagram chrome inherits Apsis type + crisp hairlines. */}
      <style>{`
        .ap-mermaid svg { max-width: 100%; height: auto; }
        .ap-mermaid .nodeLabel, .ap-mermaid .edgeLabel, .ap-mermaid .label {
          font-family: var(--font-ui) !important;
          font-size: 12.5px;
        }
        .ap-mermaid .edgeLabel rect, .ap-mermaid .edgeLabel foreignObject div {
          background-color: var(--surface-solid) !important;
        }
        .ap-mermaid .node rect, .ap-mermaid .node circle, .ap-mermaid .node polygon {
          stroke-width: 1.2px;
        }
        .ap-mermaid .cluster rect {
          rx: 8; ry: 8;
          stroke-dasharray: 3 3;
        }
      `}</style>
      <div
        className="ap-mermaid overflow-x-auto px-[14px] py-[12px]"
        dangerouslySetInnerHTML={{ __html: svg }}
      />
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
