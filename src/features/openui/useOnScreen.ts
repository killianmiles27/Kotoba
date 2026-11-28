import { useEffect, useState, type RefObject } from "react";

/* Deferred-render primitives for the OpenUI heavy paths.

   A chat transcript mounts every fenced widget/diagram at once, so pulling a
   500 KB chart vendor or the multi-megabyte Mermaid graph for blocks that sit
   far below the fold only moves the stall earlier. `useOnScreen` keeps the
   element itself mounted (focus, scroll anchoring and block height never
   jump) while the expensive child waits until it is near the viewport.

   Failure is always "load it now", never "stay blank": without
   IntersectionObserver the hook reports `true` on the first commit. */

/** True once the element is within `rootMargin` of the viewport. Latches on. */
export function useOnScreen(
  ref: RefObject<HTMLElement | null>,
  rootMargin = "320px 0px",
): boolean {
  const [onScreen, setOnScreen] = useState(false);

  useEffect(() => {
    if (onScreen) return;
    const el = ref.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setOnScreen(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setOnScreen(true);
          observer.disconnect();
        }
      },
      { rootMargin },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [onScreen, ref, rootMargin]);

  return onScreen;
}

/** One reader-visible line explaining why a heavy block stayed a code block. */
export function describeLoadError(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error ?? "");
  const firstLine = message.split("\n")[0]?.trim() ?? "";
  if (!firstLine) return "unknown error";
  return firstLine.length > 140 ? `${firstLine.slice(0, 137)}…` : firstLine;
}

/** Short, human label for each diagram language family (card subtitle). */
export const MERMAID_KIND_LABELS: ReadonlyArray<[RegExp, string]> = [
  [/^\s*(graph|flowchart)\b/i, "flowchart"],
  [/^\s*sequenceDiagram\b/i, "sequence"],
  [/^\s*classDiagram/i, "class"],
  [/^\s*stateDiagram/i, "state"],
  [/^\s*erDiagram\b/i, "entity relationship"],
  [/^\s*gantt\b/i, "gantt"],
  [/^\s{0,4}(pie|quadrantChart|requirementDiagram|xychart|sankey|block-beta|packet-beta|architecture-beta|kanban|timeline|journey|mindmap|gitGraph|C4\w+|radar-beta)\b/i, "diagram"],
];

export function mermaidKindLabel(code: string): string {
  for (const [pattern, label] of MERMAID_KIND_LABELS) {
    if (pattern.test(code)) return label;
  }
  return "diagram";
}
