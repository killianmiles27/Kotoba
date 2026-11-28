/** Bounds visible through both the viewport and all clipping ancestors. */
export function getVisibleBounds(element: HTMLElement): DOMRect {
  let left = 0;
  let top = 0;
  let right = window.innerWidth;
  let bottom = window.innerHeight;
  for (let parent = element.parentElement; parent; parent = parent.parentElement) {
    const { overflowX, overflowY } = getComputedStyle(parent);
    if (overflowX === "visible" && overflowY === "visible") continue;
    const rect = parent.getBoundingClientRect();
    if (overflowX !== "visible") {
      left = Math.max(left, rect.left);
      right = Math.min(right, rect.right);
    }
    if (overflowY !== "visible") {
      top = Math.max(top, rect.top);
      bottom = Math.min(bottom, rect.bottom);
    }
  }
  return new DOMRect(left, top, Math.max(0, right - left), Math.max(0, bottom - top));
}
